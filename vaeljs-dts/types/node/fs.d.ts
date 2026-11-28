/**
 * Node-compatible synchronous and promise-based filesystem operations.
 *
 * Available in `vjs` (`vjs-lite` omits `promises` and `node:fs/promises`,
 * providing synchronous operations only). Enabled by default unless
 * `--no-node-compat` is passed.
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
   * Directory entry returned by `readdirSync` / `readdir` with `withFileTypes: true`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Dirent {
    /**
     * Entry filename relative to the directory passed to `readdirSync` / `readdir`.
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
   * Options accepted by `cpSync()` and `promises.cp()`.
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
    /** Register a stream event listener. @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time stream event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove a stream event listener. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Pause `"data"` events. @since 0.0.0-alpha.2 */
    pause(): this;
    /** Resume `"data"` events. @since 0.0.0-alpha.2 */
    resume(): this;
    /** Pipe stream chunks into `destination`. @since 0.0.0-alpha.2 */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
    /** Close and destroy the stream. @since 0.0.0-alpha.2 */
    close(callback?: (err?: Error | null) => void): void;
    /** Destroy the stream. @since 0.0.0-alpha.2 */
    destroy(error?: Error): this;
    /** Iterate asynchronously over file chunks. @since 0.0.0-alpha.2 */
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
    /** Register a stream event listener. @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time stream event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove a stream event listener. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Write a string or byte chunk to the file. @since 0.0.0-alpha.2 */
    write(chunk: string | Uint8Array | ArrayBufferView, callback?: (err?: Error | null) => void): boolean;
    /** Write a string chunk with explicit encoding to the file. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: TextEncoding, callback?: (err?: Error | null) => void): boolean;
    /** Finish writing and close the file stream. @since 0.0.0-alpha.2 */
    end(callback?: () => void): this;
    /** Write a final chunk and close the file stream. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array | ArrayBufferView, callback?: () => void): this;
    /** Close and destroy the stream. @since 0.0.0-alpha.2 */
    close(callback?: (err?: Error | null) => void): void;
    /** Destroy the stream. @since 0.0.0-alpha.2 */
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
    /** Register a watcher event listener (`"change"`, `"error"`, `"close"`). @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time watcher event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove a watcher event listener. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Stop watching for filesystem changes. @since 0.0.0-alpha.2 */
    close(): void;
    /** Keep the event loop active while watching. @since 0.0.0-alpha.2 */
    ref(): this;
    /** Allow the event loop to exit while watching. @since 0.0.0-alpha.2 */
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
    /** Read bytes from the file handle into `buffer`. @since 0.0.0-alpha.2 */
    read<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | null,
    ): Promise<{ bytesRead: number; buffer: T }>;
    /** Write bytes from `buffer` to the file handle. @since 0.0.0-alpha.2 */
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
     * @since 0.0.0-alpha.0
     */
    readFile(path: PathInput, options?: { encoding?: null | undefined } | null): Promise<Uint8Array>;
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
    readFile(path: PathInput, options: TextEncoding | { encoding: TextEncoding }): Promise<string>;
    /**
     * Asynchronously write `data` to `path`, replacing the file if it already exists.
     *
     * @param path Destination filesystem path or `file://` URL.
     * @param data String or byte view to write.
     * @param options Encoding for string `data` (default `"utf8"`) or options object.
     * @returns Promise resolving when the write completes.
     * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
     * @since 0.0.0-alpha.0
     */
    writeFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): Promise<void>;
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
    appendFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): Promise<void>;
    /**
     * Asynchronously return `Stats` for `path`, following symbolic links.
     *
     * @param path Filesystem path or `file://` URL.
     * @returns Promise resolving to `Stats` for the resolved target.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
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
     * @since 0.0.0-alpha.0
     */
    readdir(path: PathInput, options?: { withFileTypes?: false }): Promise<string[]>;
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
    readdir(path: PathInput, options: { withFileTypes: true }): Promise<Dirent[]>;
    /**
     * Asynchronously create a directory at `path`.
     *
     * @param path Directory path or `file://` URL.
     * @param options Set `recursive: true` to create missing parent directories and ignore existing directories.
     * @returns Promise resolving when the directory exists.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @since 0.0.0-alpha.0
     */
    mkdir(path: PathInput, options?: { recursive?: boolean }): Promise<void>;
    /**
     * Asynchronously remove files and directories at `path`.
     *
     * @param path Target path or `file://` URL.
     * @param options Set `recursive: true` to delete directories and `force: true` to ignore missing paths (`ENOENT`).
     * @returns Promise resolving when removal completes.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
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
     * @since 0.0.0-alpha.0
     */
    mkdtemp(prefix: string): Promise<string>;
    /**
     * Asynchronously open `path` and return a `FileHandle`.
     *
     * @since 0.0.0-alpha.2
     */
    open(path: PathInput, flags?: string | number, mode?: string | number): Promise<FileHandle>;
    /**
     * Asynchronously test user permissions for `path`.
     *
     * @since 0.0.0-alpha.2
     */
    access(path: PathInput, mode?: number): Promise<void>;
    /**
     * Asynchronously create a symbolic link at `path` pointing to `target`.
     *
     * @since 0.0.0-alpha.2
     */
    symlink(target: PathInput, path: PathInput, type?: "dir" | "file" | "junction"): Promise<void>;
    /**
     * Asynchronously read the target of the symbolic link at `path`.
     *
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
     * @since 0.0.0-alpha.2
     */
    chmod(path: PathInput, mode: string | number): Promise<void>;
    /**
     * Asynchronously copy files or directories from `src` to `dest`.
     *
     * @since 0.0.0-alpha.2
     */
    cp(src: PathInput, dest: PathInput, options?: CpOptions): Promise<void>;
    /**
     * Asynchronously truncate (or extend) the file at `path` to `len` bytes.
     *
     * @since 0.0.0-alpha.2
     */
    truncate(path: PathInput, len?: number): Promise<void>;
    /**
     * Asynchronously watch `filename` for filesystem changes.
     *
     * @since 0.0.0-alpha.2
     */
    watch(filename: PathInput, options?: WatchOptions | TextEncoding): AsyncIterableIterator<FileChangeInfo>;
    /**
     * Filesystem access and copy mode constants.
     *
     * @since 0.0.0-alpha.0
     */
    readonly constants: FsConstants;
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
   * @since 0.0.0-alpha.0
   */
  export function readFileSync(path: PathInput, options?: { encoding?: null | undefined } | null): Uint8Array;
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
  export function readFileSync(path: PathInput, options: TextEncoding | { encoding: TextEncoding }): string;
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
  export function writeFileSync(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): void;
  /**
   * Synchronously append `data` to `path`, creating the file if it does not exist.
   *
   * @param path Destination filesystem path or `file://` URL.
   * @param data String or byte view to append.
   * @param options Encoding for string `data` (default `"utf8"`) or options object.
   * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function appendFileSync(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | { encoding?: TextEncoding | null }): void;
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
  export function statSync(path: PathInput): Stats;
  /**
   * Synchronously return `Stats` for `path`, without following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns `Stats` metadata for the entry itself (including symlinks).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function lstatSync(path: PathInput): Stats;
  /**
   * Synchronously read directory entry names.
   *
   * @param path Directory path or `file://` URL.
   * @param options Optional `{ withFileTypes?: false }`.
   * @returns Array of entry names inside `path`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readdirSync } from "node:fs";
   *
   * const entries = readdirSync("/tmp");
   * console.log(entries.length);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readdirSync(path: PathInput, options?: { withFileTypes?: false }): string[];
  /**
   * Synchronously read directory entries as `Dirent` objects.
   *
   * @param path Directory path or `file://` URL.
   * @param options `{ withFileTypes: true }`.
   * @returns Array of `Dirent` objects inside `path`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function readdirSync(path: PathInput, options: { withFileTypes: true }): Dirent[];
  /**
   * Synchronously create a directory at `path`.
   *
   * @param path Directory path or `file://` URL.
   * @param options Set `recursive: true` to create missing parent directories and succeed if already present.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function mkdirSync(path: PathInput, options?: { recursive?: boolean }): void;
  /**
   * Synchronously remove files and directories at `path`.
   *
   * @param path Target path or `file://` URL.
   * @param options Set `recursive: true` to remove directory trees and `force: true` to ignore missing paths (`ENOENT`).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function rmSync(path: PathInput, options?: { recursive?: boolean; force?: boolean }): void;
  /**
   * Synchronously remove a file or symbolic link at `path`.
   *
   * @param path File or symlink path or `file://` URL.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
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
   * @since 0.0.0-alpha.2
   */
  export function closeSync(fd: number): void;
  /**
   * Synchronously return `Stats` for open file descriptor `fd`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @returns `Stats` metadata for `fd`.
   * @since 0.0.0-alpha.2
   */
  export function fstatSync(fd: number): Stats;
  /**
   * Synchronously flush all modified file data and metadata for `fd` to storage.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @since 0.0.0-alpha.2
   */
  export function fsyncSync(fd: number): void;
  /**
   * Synchronously truncate (or extend) the file referenced by `fd` to `len` bytes.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param len Target byte length (default `0`).
   * @since 0.0.0-alpha.2
   */
  export function ftruncateSync(fd: number, len?: number): void;
  /**
   * Synchronously truncate (or extend) the file at `path` to `len` bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param len Target byte length (default `0`).
   * @since 0.0.0-alpha.2
   */
  export function truncateSync(path: PathInput, len?: number): void;
  /**
   * Synchronously test user permissions for `path`, throwing if inaccessible.
   *
   * @param path Filesystem path or `file://` URL.
   * @param mode Optional accessibility bitmask (`F_OK`, `R_OK`, `W_OK`, `X_OK`, default `F_OK`).
   * @since 0.0.0-alpha.2
   */
  export function accessSync(path: PathInput, mode?: number): void;
  /**
   * Synchronously create a symbolic link at `path` pointing to `target`.
   *
   * @param target Link target path.
   * @param path Symbolic link path to create.
   * @param type Optional Windows symlink hint (`"dir"`, `"file"`, or `"junction"`).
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
   * @since 0.0.0-alpha.2
   */
  export function chmodSync(path: PathInput, mode: string | number): void;
  /**
   * Synchronously copy files or directories from `src` to `dest`.
   *
   * @param src Source file or directory path.
   * @param dest Destination path.
   * @param options Optional copy behavior (`recursive`, `force`, `filter`, etc.).
   * @since 0.0.0-alpha.2
   */
  export function cpSync(src: PathInput, dest: PathInput, options?: CpOptions): void;
  /**
   * Open a readable stream for `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Optional encoding or stream options.
   * @returns `ReadStream` instance.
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
    /** Synchronously read from a file descriptor. @since 0.0.0-alpha.2 */
    readSync: typeof readSync;
    /** Synchronously write to a file descriptor. @since 0.0.0-alpha.2 */
    writeSync: typeof writeSync;
    /** Synchronously close a file descriptor. @since 0.0.0-alpha.2 */
    closeSync: typeof closeSync;
    /** Synchronously stat an open file descriptor. @since 0.0.0-alpha.2 */
    fstatSync: typeof fstatSync;
    /** Synchronously flush a file descriptor to disk. @since 0.0.0-alpha.2 */
    fsyncSync: typeof fsyncSync;
    /** Synchronously truncate an open file descriptor. @since 0.0.0-alpha.2 */
    ftruncateSync: typeof ftruncateSync;
    /** Synchronously truncate a file path. @since 0.0.0-alpha.2 */
    truncateSync: typeof truncateSync;
    /** Synchronously test file accessibility. @since 0.0.0-alpha.2 */
    accessSync: typeof accessSync;
    /** Synchronously create a symbolic link. @since 0.0.0-alpha.2 */
    symlinkSync: typeof symlinkSync;
    /** Synchronously read a symbolic link target. @since 0.0.0-alpha.2 */
    readlinkSync: typeof readlinkSync;
    /** Synchronously change file permissions. @since 0.0.0-alpha.2 */
    chmodSync: typeof chmodSync;
    /** Synchronously copy files or directories. @since 0.0.0-alpha.2 */
    cpSync: typeof cpSync;
    /** Open a readable file stream. @since 0.0.0-alpha.2 */
    createReadStream: typeof createReadStream;
    /** Open a writable file stream. @since 0.0.0-alpha.2 */
    createWriteStream: typeof createWriteStream;
    /** Watch a file or directory for changes. @since 0.0.0-alpha.2 */
    watch: typeof watch;
    /** Filesystem access and copy mode constants. @since 0.0.0-alpha.0 */
    readonly constants: FsConstants;
    /** Promise-based filesystem API (`node:fs/promises`). @since 0.0.0-alpha.0 */
    readonly promises: FsPromises;
  };
  /**
   * Default export object providing all `node:fs` functions, `constants`, and `promises`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
