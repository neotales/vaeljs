/**
 * Node-compatible promise-based filesystem operations.
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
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
   * Filesystem path string or `file://` URL-like object.
   *
   * @since 0.0.0-alpha.0
   */
  export type PathInput = string | { readonly href: string; readonly protocol: string };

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
     * @since 0.0.0-alpha.0
     */
    isFile(): boolean;
    /**
     * Return `true` if the entry is a directory.
     *
     * @returns `true` for a directory, otherwise `false`.
     * @since 0.0.0-alpha.0
     */
    isDirectory(): boolean;
    /**
     * Return `true` if the entry is a symbolic link.
     *
     * @returns `true` for a symbolic link, otherwise `false`.
     * @since 0.0.0-alpha.0
     */
    isSymbolicLink(): boolean;
    /**
     * Return `true` if the entry is a FIFO (named pipe).
     *
     * @returns `true` for a FIFO, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    isFIFO(): boolean;
    /**
     * Return `true` if the entry is a socket.
     *
     * @returns `true` for a socket, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    isSocket(): boolean;
    /**
     * Return `true` if the entry is a block device.
     *
     * @returns `true` for a block device, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    isBlockDevice(): boolean;
    /**
     * Return `true` if the entry is a character device.
     *
     * @returns `true` for a character device, otherwise `false`.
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
     * Entry filename relative to the directory passed to `readdir`.
     *
     * @since 0.0.0-alpha.0
     */
    readonly name: string;
    /**
     * Path to the parent directory containing this entry.
     *
     * @since 0.0.0-alpha.2
     */
    readonly parentPath: string;
    /**
     * Return `true` if the entry is a regular file.
     *
     * @returns `true` for a regular file, otherwise `false`.
     * @since 0.0.0-alpha.0
     */
    isFile(): boolean;
    /**
     * Return `true` if the entry is a directory.
     *
     * @returns `true` for a directory, otherwise `false`.
     * @since 0.0.0-alpha.0
     */
    isDirectory(): boolean;
    /**
     * Return `true` if the entry is a symbolic link.
     *
     * @returns `true` for a symbolic link, otherwise `false`.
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
    readonly COPYFILE_FICLONE_FORCE: number;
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
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback to remove.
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
    /** Read bytes from the file handle into `buffer`. @since 0.0.0-alpha.2 */
    read<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | null,
    ): Promise<FileReadResult<T>>;
    /** Write bytes from `buffer` to the file handle. @since 0.0.0-alpha.2 */
    write<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | null,
    ): Promise<FileWriteResult<T>>;
    /** Write string `data` to the file handle. @since 0.0.0-alpha.2 */
    write(data: string, position?: number | null, encoding?: TextEncoding): Promise<FileWriteResult<string>>;
    /** Read remaining contents of the handle as bytes. @since 0.0.0-alpha.2 */
    readFile(options?: { encoding?: null | undefined } | null): Promise<Uint8Array>;
    /** Read remaining contents of the handle as a decoded string. @since 0.0.0-alpha.2 */
    readFile(options: TextEncoding | { encoding: TextEncoding }): Promise<string>;
    /** Write `data` to the file handle. @since 0.0.0-alpha.2 */
    writeFile(
      data: string | Uint8Array | ArrayBufferView,
      options?: TextEncoding | { encoding?: TextEncoding | null },
    ): Promise<void>;
    /** Append `data` to the file handle. @since 0.0.0-alpha.2 */
    appendFile(
      data: string | Uint8Array | ArrayBufferView,
      options?: TextEncoding | { encoding?: TextEncoding | null },
    ): Promise<void>;
    /** Return `Stats` for the open file handle. @since 0.0.0-alpha.2 */
    stat(): Promise<Stats>;
    /** Flush modified file data and metadata to disk. @since 0.0.0-alpha.2 */
    sync(): Promise<void>;
    /** Flush modified file data (without metadata) to disk. @since 0.0.0-alpha.2 */
    datasync(): Promise<void>;
    /** Truncate or extend the file to `len` bytes (default `0`). @since 0.0.0-alpha.2 */
    truncate(len?: number): Promise<void>;
    /** Change file permissions on the open handle. @since 0.0.0-alpha.2 */
    chmod(mode: string | number): Promise<void>;
    /** Close the file handle. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the file handle automatically on `await using`. @since 0.0.0-alpha.2 */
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
   * @since 0.0.0-alpha.0
   */
  export function readFile(path: PathInput, options?: { encoding?: null | undefined } | null): Promise<Uint8Array>;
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
  export function readFile(path: PathInput, options: TextEncoding | { encoding: TextEncoding }): Promise<string>;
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
  export function writeFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): Promise<void>;
  /**
   * Asynchronously append `data` to `path`, creating the file if it does not exist.
   *
   * @param path Destination filesystem path or `file://` URL.
   * @param data String or byte view to append.
   * @param options Encoding for string `data` (default `"utf8"`) or options object.
   * @returns Promise resolving when the append completes.
   * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function appendFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): Promise<void>;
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
  export function stat(path: PathInput): Promise<Stats>;
  /**
   * Asynchronously return `Stats` for `path`, without following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns Promise resolving to `Stats` for the entry itself (including symlinks).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function lstat(path: PathInput): Promise<Stats>;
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
   * @since 0.0.0-alpha.0
   */
  export function readdir(path: PathInput, options?: { withFileTypes?: false }): Promise<string[]>;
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
  export function readdir(path: PathInput, options: { withFileTypes: true }): Promise<Dirent[]>;
  /**
   * Asynchronously create a directory at `path`.
   *
   * @param path Directory path or `file://` URL.
   * @param options Set `recursive: true` to create missing parent directories and succeed if already present.
   * @returns Promise resolving when the directory exists.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function mkdir(path: PathInput, options?: { recursive?: boolean }): Promise<void>;
  /**
   * Asynchronously remove files and directories at `path`.
   *
   * @param path Target path or `file://` URL.
   * @param options Set `recursive: true` to remove directory trees and `force: true` to ignore missing paths (`ENOENT`).
   * @returns Promise resolving when removal completes.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function rm(path: PathInput, options?: { recursive?: boolean; force?: boolean }): Promise<void>;
  /**
   * Asynchronously remove a file or symbolic link at `path`.
   *
   * @param path File or symlink path or `file://` URL.
   * @returns Promise resolving when the entry is removed.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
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
   * @since 0.0.0-alpha.2
   */
  export function cp(src: PathInput, dest: PathInput, options?: CpOptions): Promise<void>;
  /**
   * Asynchronously truncate (or extend) the file at `path` to `len` bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param len Target byte length (default `0`).
   * @returns Promise resolving when truncation completes.
   * @since 0.0.0-alpha.2
   */
  export function truncate(path: PathInput, len?: number): Promise<void>;
  /**
   * Return an async iterator yielding filesystem change events for `filename`.
   *
   * @param filename File or directory path to watch.
   * @param options Optional watch settings or encoding string.
   * @returns Async iterator of `FileChangeInfo` events.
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
    /** Filesystem access and copy mode constants. @since 0.0.0-alpha.0 */
    readonly constants: FsConstants;
  };
  /**
   * Default export object providing all `node:fs/promises` functions and `constants`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
