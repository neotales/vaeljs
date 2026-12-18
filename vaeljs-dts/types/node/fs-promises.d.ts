/**
 * Node-compatible promise-based filesystem operations.
 *
 * Available in both `vjs` and native `vjs-lite` runtimes (not available on
 * `wasm32`). Enabled by default unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
 *
 * await mkdir("/tmp/vael-promises-demo", { recursive: true });
 * await writeFile("/tmp/vael-promises-demo/note.txt", "async fs", "utf8");
 * console.log(await readFile("/tmp/vael-promises-demo/note.txt", "utf8"));
 * await rm("/tmp/vael-promises-demo", { recursive: true, force: true });
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:fs/promises" {
  /**
   * Supported text encodings for filesystem string operations.
   *
   * @since 0.0.0-alpha.0
   */
  export type TextEncoding = "utf8" | "utf-8" | "hex" | "base64" | "base64url" | "latin1" | "ascii";
  /**
   * Filesystem path string, UTF-8 `Uint8Array` / `Buffer`, or `file://` URL-like object.
   *
   * `SharedArrayBuffer` views and non-`Uint8Array` views throw `TypeError` with
   * `code` `"ERR_INVALID_ARG_TYPE"`. A `Uint8Array` / `Buffer` that is not valid
   * UTF-8, or that contains a NUL byte, throws `TypeError` with `code`
   * `"ERR_INVALID_ARG_VALUE"`. Empty paths and string paths containing a NUL
   * byte throw `Error` with `code` `"EINVAL"`. Available on `vjs` and native
   * `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.0
   */
  export type PathInput = string | Uint8Array | { readonly href: string; readonly protocol: string };
  /**
   * Alias of {@link PathInput}.
   *
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export type PathLike = PathInput;
  /**
   * Timestamp accepted by `utimes`: a `Date`, finite Unix seconds, or a numeric string.
   *
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export type TimeLike = Date | number | string;


  /** Options for `stat*`/`fstat*` (NFS-20). */
  /** Options for `readFile`/`readFileSync`. */
  export interface ReadFileOptions {
    encoding?: TextEncoding | null;
    flag?: string | number;
    mode?: number | string;
    signal?: AbortSignalLike;
  }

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
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isFile(): boolean;
    /**
     * Return whether the entry is a isDirectory entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isDirectory(): boolean;
    /**
     * Return whether the entry is a isSymbolicLink entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isSymbolicLink(): boolean;
    /**
     * Return whether the entry is a isFIFO entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isFIFO(): boolean;
    /**
     * Return whether the entry is a isSocket entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isSocket(): boolean;
    /**
     * Return whether the entry is a isBlockDevice entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
     * ```
     */
    isBlockDevice(): boolean;
    /**
     * Return whether the entry is a isCharacterDevice entry.
     * @example
     * ```ts
     * import { stat } from "node:fs/promises";
     * console.log((await stat("/tmp", { bigint: true })).isFile());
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
   * File metadata returned by `stat` and `lstat`.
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/etc/hosts");
     * console.log(s.isFile());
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/tmp");
     * console.log(s.isDirectory()); // true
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
     * import { lstat } from "node:fs/promises";
     *
     * const s = await lstat("/tmp");
     * console.log(s.isSymbolicLink());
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/tmp");
     * console.log(s.isFIFO()); // false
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/tmp");
     * console.log(s.isSocket()); // false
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/tmp");
     * console.log(s.isBlockDevice()); // false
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
     * import { stat } from "node:fs/promises";
     *
     * const s = await stat("/dev/null");
     * console.log(s.isCharacterDevice());
     * ```
     * @since 0.0.0-alpha.2
     */
    isCharacterDevice(): boolean;
  }

  /**
   * Directory entry returned by `readdir` with `withFileTypes: true`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Dirent {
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
     * With `{ recursive: true, withFileTypes: true }`, this is the directory that
     * contains the entry. Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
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
     * import { readdir } from "node:fs/promises";
     *
     * const entries = await readdir("/tmp", { withFileTypes: true });
     * console.log(entries.filter((e) => e.isFile()).map((e) => e.name));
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
     * import { readdir } from "node:fs/promises";
     *
     * const entries = await readdir("/tmp", { withFileTypes: true });
     * console.log(entries.filter((e) => e.isDirectory()).map((e) => e.name));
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
     * import { readdir } from "node:fs/promises";
     *
     * const entries = await readdir("/tmp", { withFileTypes: true });
     * console.log(entries.some((e) => e.isSymbolicLink()));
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
     * import type { AbortSignalLike } from "node:fs/promises";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * signal.addEventListener("abort", () => console.log("watch stopped"), { once: true });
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
     * import type { AbortSignalLike } from "node:fs/promises";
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
   * Options accepted by `cp()`.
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
   * Change event object yielded by `fs/promises.watch()`.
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
   * Result returned by `FileHandle.read()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FileReadResult<T extends ArrayBufferView = ArrayBufferView> {
    /** Number of bytes read into `buffer`. @since 0.0.0-alpha.2 */
    bytesRead: number;
    /** Target buffer populated by the read. @since 0.0.0-alpha.2 */
    buffer: T;
  }

  /**
   * Result returned by `FileHandle.write()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FileWriteResult<T = ArrayBufferView | string> {
    /** Number of bytes written. @since 0.0.0-alpha.2 */
    bytesWritten: number;
    /** Source buffer or string passed to `write()`. @since 0.0.0-alpha.2 */
    buffer: T;
  }

  /**
   * Promise-based open file descriptor wrapper returned by `open()`.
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
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/etc/hosts", "r");
     * const buf = new Uint8Array(64);
     * const { bytesRead } = await handle.read(buf, 0, buf.length, 0);
     * console.log(bytesRead);
     * ```
     * @since 0.0.0-alpha.2
     */
    read<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | bigint | null,
    ): Promise<FileReadResult<T>>;
    /**
     * Write bytes from `buffer` to the file handle.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-fh.bin", "w");
     * const { bytesWritten } = await handle.write(new Uint8Array([1, 2, 3]), 0, 3, 0);
     * console.log(bytesWritten); // 3
     * ```
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-fh.txt", "w");
     * const { bytesWritten } = await handle.write("hello", 0, "utf8");
     * console.log(bytesWritten); // 5
     * ```
     * @since 0.0.0-alpha.2
     */
    write<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | bigint | null,
    ): Promise<FileWriteResult<T>>;
    /** Write string `data` to the file handle. @since 0.0.0-alpha.2 */
    write(data: string, position?: number | bigint | null, encoding?: TextEncoding): Promise<FileWriteResult<string>>;
    /**
     * Read remaining contents of the handle as bytes.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/etc/hosts", "r");
     * const raw = await handle.readFile();
     * console.log(raw.byteLength);
     * ```
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/etc/hosts", "r");
     * const text = await handle.readFile("utf8");
     * console.log(text.length);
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
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-fh-write.txt", "w");
     * await handle.writeFile("payload", "utf8");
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
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-fh-append.txt", "a");
     * await handle.appendFile("line\n", "utf8");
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
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/etc/hosts", "r");
     * console.log((await handle.stat()).size);
     * ```
     * @since 0.0.0-alpha.2
     */
    stat(options?: StatOptions): Promise<Stats | BigIntStats>;
    /**
     * Change ownership of the open file.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * await handle.chown(1000, 1000);
     * ```
     */
    chown(uid: number, gid: number): Promise<void>;
    /**
     * Set access/modification times of the open file.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * await handle.utimes(new Date(), new Date());
     * ```
     */
    utimes(atime: Date | number | string, mtime: Date | number | string): Promise<void>;
    /**
     * Read into multiple buffers.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * await handle.readv([new Uint8Array(4)], 0);
     * ```
     */
    readv(buffers: ArrayBufferView[], position?: number | bigint | null): Promise<{ bytesRead: number; buffers: ArrayBufferView[] }>;
    /**
     * Write multiple buffers.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "w");
     * await handle.writev([new Uint8Array([1])], 0);
     * ```
     */
    writev(buffers: ArrayBufferView[], position?: number | bigint | null): Promise<{ bytesWritten: number; buffers: ArrayBufferView[] }>;
    /**
     * Create a read stream from this handle.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * const stream = handle.createReadStream();
     * ```
     */
    createReadStream(options?: object): unknown;
    /**
     * Create a write stream from this handle.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "w");
     * const stream = handle.createWriteStream();
     * ```
     */
    createWriteStream(options?: object): unknown;
    /**
     * Return a web `ReadableStream` over this handle.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * const stream = handle.readableWebStream();
     * ```
     */
    readableWebStream(options?: object): ReadableStream;
    /**
     * Iterate lines of the file asynchronously.
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     * const handle = await open("/tmp/file", "r");
     * for await (const line of handle.readLines()) {}
     * ```
     */
    readLines(options?: object): AsyncIterable<string>;
    /**
     * Flush modified file data and metadata to disk.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-sync.txt", "w");
     * await handle.writeFile("important", "utf8");
     * await handle.sync();
     * ```
     * @since 0.0.0-alpha.2
     */
    sync(): Promise<void>;
    /**
     * Flush modified file data (without metadata) to disk.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-datasync.txt", "w");
     * await handle.writeFile("data", "utf8");
     * await handle.datasync();
     * ```
     * @since 0.0.0-alpha.2
     */
    datasync(): Promise<void>;
    /**
     * Truncate or extend the file to `len` bytes (default `0`).
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-trunc.txt", "w+");
     * await handle.writeFile("abcdef", "utf8");
     * await handle.truncate(3);
     * ```
     * @since 0.0.0-alpha.2
     */
    truncate(len?: number): Promise<void>;
    /**
     * Change file permissions on the open handle.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * await using handle = await open("/tmp/vael-chmod.txt", "w");
     * await handle.chmod(0o600);
     * ```
     * @since 0.0.0-alpha.2
     */
    chmod(mode: string | number): Promise<void>;
    /**
     * Close the file handle.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * const handle = await open("/etc/hosts", "r");
     * await handle.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the file handle automatically on `await using`.
     *
     * @example
     * ```ts
     * import { open } from "node:fs/promises";
     *
     * {
     *   await using handle = await open("/etc/hosts", "r");
     *   console.log(handle.fd);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Asynchronously read the entire contents of `path` as bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Optional object with `encoding: null | undefined` (or `null`).
   * @returns Promise resolving to a `Buffer` (`Uint8Array` subclass) containing the file bytes.
   * @throws {TypeError} on invalid `path` or `options` types.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, `"ERR_FS_FILE_TOO_LARGE"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readFile } from "node:fs/promises";
   *
   * const bytes = await readFile("/etc/hosts");
   * console.log(bytes.byteLength);
   * ```
   * @example
   * ```ts
   * import { readFile } from "node:fs/promises";
   *
   * const text = await readFile("/etc/hosts", { encoding: "utf8" });
   * console.log(text.length);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readFile(path: PathInput, options?: ReadFileOptions | null): Promise<Uint8Array>;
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
  export function readFile(path: PathInput, options: TextEncoding | ReadFileOptions): Promise<string>;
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
   * import { readFile, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-async.txt", "hello", "utf8");
   * console.log(await readFile("/tmp/vael-async.txt", "utf8"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | import("node:fs").WriteFileOptions): Promise<void>;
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
   * import { appendFile } from "node:fs/promises";
   *
   * await appendFile("/tmp/vael-log.txt", "entry\n", "utf8");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function appendFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | import("node:fs").WriteFileOptions): Promise<void>;
  /**
   * Asynchronously return `Stats` for `path`, following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns Promise resolving to `Stats` for the resolved entry.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { stat } from "node:fs/promises";
   *
   * const info = await stat("/tmp");
   * console.log(info.isDirectory());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function stat(path: PathInput, options: StatOptions & { bigint: true }): Promise<BigIntStats>;
  export function stat(path: PathInput, options?: StatOptions): Promise<Stats>;
  /**
   * Asynchronously return `Stats` for `path`, without following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns Promise resolving to `Stats` for the entry itself (including symlinks).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { lstat } from "node:fs/promises";
   *
   * const info = await lstat("/tmp");
   * console.log(info.isSymbolicLink());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function lstat(path: PathInput, options: StatOptions & { bigint: true }): Promise<BigIntStats>;
  export function lstat(path: PathInput, options?: StatOptions): Promise<Stats>;
  /**
   * Asynchronously read directory entry names.
   *
   * @param path Directory path or `file://` URL.
   * @param options Optional `{ withFileTypes?: false }`.
   * @returns Promise resolving to an array of entry names inside `path`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readdir } from "node:fs/promises";
   *
   * const names = await readdir("/tmp");
   * console.log(names.length);
   * ```
   * @example
   * ```ts
   * import { readdir } from "node:fs/promises";
   *
   * const entries = await readdir("/tmp", { withFileTypes: true });
   * console.log(entries.map((e) => e.name));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readdir(path: PathInput, options?: { withFileTypes?: false; recursive?: boolean }): Promise<string[]>;
  /**
   * Asynchronously read directory entries as `Dirent` objects.
   *
   * @param path Directory path or `file://` URL.
   * @param options `{ withFileTypes: true }`.
   * @returns Promise resolving to an array of `Dirent` objects inside `path`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function readdir(path: PathInput, options: { withFileTypes: true; recursive?: boolean }): Promise<Dirent[]>;
  /**
   * Asynchronously create a directory at `path`.
   *
   * @param path Directory path or `file://` URL.
   * @param options Set `recursive: true` to create missing parent directories and succeed if already present.
   * @returns Promise resolving when the directory exists.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { mkdir } from "node:fs/promises";
   *
   * await mkdir("/tmp/vael-app/logs", { recursive: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdir(path: PathInput, options?: number | string | import("node:fs").MkdirOptions): Promise<void>;
  /**
   * Asynchronously remove files and directories at `path`.
   *
   * @param path Target path or `file://` URL.
   * @param options Set `recursive: true` to remove directory trees and `force: true` to ignore missing paths (`ENOENT`).
   * @returns Promise resolving when removal completes.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { rm } from "node:fs/promises";
   *
   * await rm("/tmp/vael-app", { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function rm(path: PathInput, options?: { recursive?: boolean; force?: boolean }): Promise<void>;
  /**
   * Remove a directory.
   *
   * @param path Directory to remove.
   * @param options Recursive and retry options. `retryDelay` waits on a timer between attempts when `node:timers` is available, and does not busy-spin the isolate.
   * @returns Promise that settles when the directory is removed.
   * @example
   * ```ts
   * import { mkdirSync } from "node:fs";
   * import { rmdir } from "node:fs/promises";
   *
   * mkdirSync("/tmp/vael-rmdir-p");
   * await rmdir("/tmp/vael-rmdir-p");
   * ```
   */
  export function rmdir(path: PathInput, options?: { recursive?: boolean; maxRetries?: number; retryDelay?: number }): Promise<void>;
  /**
   * Asynchronously remove a file or symbolic link at `path`.
   *
   * @param path File or symlink path or `file://` URL.
   * @returns Promise resolving when the entry is removed.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { unlink, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-temp.txt", "tmp");
   * await unlink("/tmp/vael-temp.txt");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function unlink(path: PathInput): Promise<void>;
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
   * import { rename, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-old.txt", "data");
   * await rename("/tmp/vael-old.txt", "/tmp/vael-new.txt");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function rename(oldPath: PathInput, newPath: PathInput): Promise<void>;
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
   * import { constants, copyFile, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-src.txt", "copy");
   * await copyFile("/tmp/vael-src.txt", "/tmp/vael-dst.txt", constants.COPYFILE_EXCL);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function copyFile(src: PathInput, dest: PathInput, mode?: number): Promise<void>;
  /**
   * Asynchronously compute the canonical pathname for `path`.
   *
   * @param path Path or `file://` URL to canonicalize.
   * @returns Promise resolving to the canonicalized path string.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { realpath } from "node:fs/promises";
   *
   * console.log(await realpath("/tmp"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function realpath(path: PathInput): Promise<string>;
  /**
   * Asynchronously create a unique temporary directory starting with `prefix`.
   *
   * Appends 6 random alphanumeric characters to `prefix` and creates the
   * directory (mode `0o700` on Unix). The parent directory must already exist.
   *
   * @param prefix Path prefix for the new temporary directory.
   * @returns Promise resolving to the path of the created temporary directory.
   * @throws {TypeError} when `prefix` is not a string.
   * @throws {Error} with `code` `"EINVAL"` (empty/NUL prefix), `"ENOENT"`, `"EACCES"`, or `"EIO"`.
   * @example
   * ```ts
   * import { mkdtemp, rm } from "node:fs/promises";
   *
   * const dir = await mkdtemp("/tmp/vael-");
   * console.log(dir);
   * await rm(dir, { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdtemp(prefix: string): Promise<string>;
  /**
   * Asynchronously open `path` and return a `FileHandle`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param flags Open flags string or numeric bitmask (default `"r"`).
   * @param mode POSIX file permissions when creating a file (default `0o666`).
   * @returns Promise resolving to an open `FileHandle`.
   * @example
   * ```ts
   * import { open } from "node:fs/promises";
   *
   * await using fh = await open("/etc/hosts", "r");
   * console.log((await fh.stat()).size);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function open(
    path: PathInput,
    flags?: string | number,
    mode?: string | number,
  ): Promise<FileHandle>;
  /**
   * Asynchronously test user permissions for `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param mode Optional accessibility bitmask (`F_OK`, `R_OK`, `W_OK`, `X_OK`, default `F_OK`).
   * @returns Promise resolving if accessible, or rejecting on failure.
   * @example
   * ```ts
   * import { access, constants } from "node:fs/promises";
   *
   * await access("/etc/hosts", constants.R_OK);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function access(path: PathInput, mode?: number): Promise<void>;
  /**
   * Asynchronously create a symbolic link at `path` pointing to `target`.
   *
   * @param target Link target path.
   * @param path Symbolic link path to create.
   * @param type Optional Windows symlink hint (`"dir"`, `"file"`, or `"junction"`).
   * @returns Promise resolving when the symlink is created.
   * @example
   * ```ts
   * import { symlink } from "node:fs/promises";
   *
   * await symlink("/etc/hosts", "/tmp/vael-hosts-link", "file");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function symlink(
    target: PathInput,
    path: PathInput,
    type?: "dir" | "file" | "junction",
  ): Promise<void>;
  /**
   * Asynchronously read the target of the symbolic link at `path` as a string.
   *
   * @param path Symbolic link path or `file://` URL.
   * @param options Optional encoding (`"utf8"` default).
   * @returns Promise resolving to the symlink target string.
   * @example
   * ```ts
   * import { readlink } from "node:fs/promises";
   *
   * const target = await readlink("/tmp/vael-hosts-link");
   * console.log(target);
   * ```
   * @example
   * ```ts
   * import { readlink } from "node:fs/promises";
   *
   * const raw = await readlink("/tmp/vael-hosts-link", "buffer");
   * console.log(raw.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function readlink(
    path: PathInput,
    options?: TextEncoding | { encoding?: TextEncoding } | null,
  ): Promise<string>;
  /**
   * Asynchronously read the target of the symbolic link at `path` as raw bytes.
   *
   * @param path Symbolic link path or `file://` URL.
   * @param options `{ encoding: "buffer" }`.
   * @returns Promise resolving to the symlink target as `Uint8Array`.
   * @since 0.0.0-alpha.2
   */
  export function readlink(
    path: PathInput,
    options: "buffer" | { encoding: "buffer" },
  ): Promise<Uint8Array>;
  /**
   * Asynchronously change the permissions of `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param mode Numeric or octal string file mode.
   * @returns Promise resolving when permissions are updated.
   * @example
   * ```ts
   * import { chmod, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-script.sh", "#!/bin/sh\n");
   * await chmod("/tmp/vael-script.sh", 0o755);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function chmod(path: PathInput, mode: string | number): Promise<void>;
  /**
   * Asynchronously copy files or directories from `src` to `dest`.
   *
   * @param src Source file or directory path.
   * @param dest Destination path.
   * @param options Optional copy behavior (`recursive`, `force`, `filter`, etc.).
   * @returns Promise resolving when the copy completes.
   * @example
   * ```ts
   * import { cp } from "node:fs/promises";
   *
   * await cp("/tmp/vael-src-dir", "/tmp/vael-dst-dir", { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cp(src: PathInput, dest: PathInput, options?: CpOptions): Promise<void>;
  /**
   * Asynchronously truncate (or extend) the file at `path` to `len` bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param len Target byte length (default `0`).
   * @returns Promise resolving when truncation completes.
   * @example
   * ```ts
   * import { truncate, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-trunc.txt", "hello world");
   * await truncate("/tmp/vael-trunc.txt", 5);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function truncate(path: PathInput, len?: number): Promise<void>;
  /**
   * Return an async iterator yielding filesystem change events for `filename`.
   *
   * @param filename File or directory path to watch.
   * @param options Optional watch settings or encoding string.
   * @returns Async iterator of `FileChangeInfo` events.
   * @example
   * ```ts
   * import { watch } from "node:fs/promises";
   *
   * const ac = new AbortController();
   * for await (const ev of watch("/tmp", { signal: ac.signal })) {
   *   console.log(ev.eventType, ev.filename);
   *   ac.abort();
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function watch(
    filename: PathInput,
    options?: WatchOptions | TextEncoding,
  ): AsyncIterableIterator<FileChangeInfo>;
  /**
   * Filesystem access and copy mode constants.
   *
   * @since 0.0.0-alpha.0
   */
  /**
   * Change the access and modification times of `path`, following symbolic links.
   *
   * Regular files work on Linux, macOS, and Windows. Directory timestamps may throw
   * `"EACCES"` on Windows. Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param atime Access time as a `Date`, finite Unix seconds, or numeric string.
   * @param mtime Modification time in the same forms as `atime`.
   * @returns Promise resolving when the timestamps are updated.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` for an invalid path or time type.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` for `NaN` or non-finite times.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { stat, utimes, writeFile } from "node:fs/promises";
   *
   * await writeFile("/tmp/vael-utimes.txt", "t");
   * await utimes("/tmp/vael-utimes.txt", new Date(), "1700000000");
   * console.log((await stat("/tmp/vael-utimes.txt")).mtimeMs);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function utimes(path: PathInput, atime: TimeLike, mtime: TimeLike): Promise<void>;
  export const constants: FsConstants;

  /**
   * Default export mirroring `node:fs/promises` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Asynchronously read file contents. @since 0.0.0-alpha.0 */
    readFile: typeof readFile;
    /** Asynchronously write file contents. @since 0.0.0-alpha.0 */
    writeFile: typeof writeFile;
    /** Asynchronously append file contents. @since 0.0.0-alpha.0 */
    appendFile: typeof appendFile;
    /** Asynchronously stat a path, following symlinks. @since 0.0.0-alpha.0 */
    stat: typeof stat;
    /** Asynchronously stat a path without following symlinks. @since 0.0.0-alpha.0 */
    lstat: typeof lstat;
    /** Asynchronously read directory entries. @since 0.0.0-alpha.0 */
    readdir: typeof readdir;
    /** Asynchronously create a directory. @since 0.0.0-alpha.0 */
    mkdir: typeof mkdir;
    /** Asynchronously remove files or directories. @since 0.0.0-alpha.0 */
    rm: typeof rm;
    /** Asynchronously remove a file or symlink. @since 0.0.0-alpha.0 */
    unlink: typeof unlink;
    /** Asynchronously rename a file or directory. @since 0.0.0-alpha.0 */
    rename: typeof rename;
    /** Asynchronously copy a file. @since 0.0.0-alpha.0 */
    copyFile: typeof copyFile;
    /** Asynchronously canonicalize a path. @since 0.0.0-alpha.0 */
    realpath: typeof realpath;
    /** Asynchronously create a unique temporary directory. @since 0.0.0-alpha.0 */
    mkdtemp: typeof mkdtemp;
    /** Asynchronously open a file handle. @since 0.0.0-alpha.2 */
    open: typeof open;
    /** Asynchronously check file accessibility. @since 0.0.0-alpha.2 */
    access: typeof access;
    /** Asynchronously create a symbolic link. @since 0.0.0-alpha.2 */
    symlink: typeof symlink;
    /** Asynchronously read a symbolic link target. @since 0.0.0-alpha.2 */
    readlink: typeof readlink;
    /** Asynchronously change file permissions. @since 0.0.0-alpha.2 */
    chmod: typeof chmod;
    /** Asynchronously copy files or directories. @since 0.0.0-alpha.2 */
    cp: typeof cp;
    /** Asynchronously truncate a file. @since 0.0.0-alpha.2 */
    truncate: typeof truncate;
    /** Asynchronously watch for file changes. @since 0.0.0-alpha.2 */
    watch: typeof watch;
    /** Change file access and modification times. @since 0.0.0-alpha.12 */
    utimes: typeof utimes;
    /** Filesystem access and copy mode constants. @since 0.0.0-alpha.0 */
    chown: typeof chown;
    lchown: typeof lchown;
    lchmod: typeof lchmod;
    lutimes: typeof lutimes;
    link: typeof link;
    statfs: typeof statfs;
    opendir: typeof opendir;
    glob: typeof glob;
    mkdtempDisposable: typeof mkdtempDisposable;
    mkstemp: typeof mkstemp;
    readonly constants: FsConstants;
  };

  /**
   * Change file ownership.
   * @example
   * ```ts
   * import { chown } from "node:fs/promises";
   * await chown("/tmp/file", 1000, 1000);
   * ```
   */
  export function chown(path: PathInput, uid: number, gid: number): Promise<void>;
  /**
   * Change ownership of a symlink itself.
   * @example
   * ```ts
   * import { lchown } from "node:fs/promises";
   * await lchown("/tmp/link", 1000, 1000);
   * ```
   */
  export function lchown(path: PathInput, uid: number, gid: number): Promise<void>;
  /**
   * Change permissions of a symlink itself.
   * @example
   * ```ts
   * import { lchmod } from "node:fs/promises";
   * await lchmod("/tmp/link", 0o777);
   * ```
   */
  export function lchmod(path: PathInput, mode: number | string): Promise<void>;
  /**
   * Set times of a symlink itself.
   * @example
   * ```ts
   * import { lutimes } from "node:fs/promises";
   * await lutimes("/tmp/link", new Date(), new Date());
   * ```
   */
  export function lutimes(path: PathInput, atime: Date | number | string, mtime: Date | number | string): Promise<void>;
  /**
   * Create a hard link.
   * @example
   * ```ts
   * import { link } from "node:fs/promises";
   * await link("/tmp/a.txt", "/tmp/b.txt");
   * ```
   */
  export function link(existingPath: PathInput, newPath: PathInput): Promise<void>;
  /**
   * Return filesystem statistics.
   * @example
   * ```ts
   * import { statfs } from "node:fs/promises";
   * const stats = await statfs("/tmp");
   * ```
   */
  export function statfs(path: PathInput): Promise<StatFs>;
  /**
   * Open a directory for iteration.
   * @example
   * ```ts
   * import { opendir } from "node:fs/promises";
   * const dir = await opendir("/tmp");
   * ```
   */
  export function opendir(path: PathInput, options?: { encoding?: string | null }): Promise<Dir>;
  /**
   * Match paths against a glob pattern. Returns an async iterable
   * directly (not a promise), matching Node.
   * @example
   * ```ts
   * import { glob } from "node:fs/promises";
   * for await (const file of glob("/tmp/*.txt")) {}
   * ```
   */
  export function glob(pattern: string | string[], options: { cwd?: string | URL; withFileTypes: true; exclude?: string[] | ((entry: string | Dirent) => boolean) }): AsyncIterableIterator<Dirent>;
  export function glob(pattern: string | string[], options?: { cwd?: string | URL; withFileTypes?: boolean; exclude?: string[] | ((entry: string | Dirent) => boolean) }): AsyncIterableIterator<string>;
  /**
   * Create a disposable temp directory.
   * @example
   * ```ts
   * import { mkdtempDisposable } from "node:fs/promises";
   * const dir = await mkdtempDisposable("/tmp/dir-");
   * ```
   */
  export function mkdtempDisposable(prefix: string): Promise<{ path: string; remove(): Promise<void>; [Symbol.asyncDispose](): Promise<void> }>;
  /**
   * Create a unique temp file, returning a handle.
   * @example
   * ```ts
   * import { mkstemp } from "node:fs/promises";
   * const handle = await mkstemp("/tmp/tmp-");
   * ```
   */
  export function mkstemp(prefix: string): Promise<{ path: string; handle: FileHandle }>;
  /**
   * Default export object providing all `node:fs/promises` functions and `constants`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
