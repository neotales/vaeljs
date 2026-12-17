/**
 * Async-first and synchronous SSH command execution and native SFTP
 * (`conn.sftp.*`) with mandatory host-key verification.
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`)
 * with both async worker-pool methods and `*Sync` counterparts; not available
 * on `wasm32`. Enforces explicit
 * host-key pinning via `hostKey` or in-memory `knownHosts`, supports password,
 * in-memory private-key, and explicit SSH agent authentication (including
 * `agentSocket` for Unix sockets and Windows OpenSSH named pipes such as
 * `\\.\pipe\openssh-ssh-agent`), and never reads user `~/.ssh/` configuration
 * or identity files.
 *
 * @example
 * ```ts
 * import { connect } from "vael:ssh";
 *
 * await using conn = await connect({
 *   host: "127.0.0.1",
 *   port: 2222,
 *   username: "deploy",
 *   knownHosts: "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
 *   agent: true,
 * });
 * const res = await conn.exec("uname -a");
 * console.log(res.status, res.stdout.byteLength);
 * const entries = await conn.sftp.readDir("/tmp");
 * console.log(entries.length);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:ssh" {
  /**
   * Maximum command byte length accepted by `SshConnection.exec` and
   * `SshConnection.execSync` (32 KiB / 32,768 bytes). A longer command is
   * rejected before a channel opens and leaves the connection open.
   *
   * @since 0.0.0-alpha.0
   */
  export const MAX_COMMAND_BYTES: 32768;

  /**
   * Maximum captured byte length per stream (8 MiB each for stdout and stderr).
   * If either stream exceeds the limit after the exec channel is open, exec
   * fails, drops the transport, and closes the connection. A pre-flight
   * `command.length > MAX_COMMAND_BYTES` rejection does not.
   *
   * @since 0.0.0-alpha.0
   */
  export const MAX_OUTPUT_BYTES: 8388608;

  /**
   * Default TCP/handshake connect timeout in milliseconds (`15_000`).
   *
   * @since 0.0.0-alpha.0
   */
  export const DEFAULT_CONNECT_TIMEOUT_MS: 15000;

  /**
   * Default per-command execution timeout in milliseconds (`30_000`).
   *
   * @since 0.0.0-alpha.0
   */
  export const DEFAULT_EXEC_TIMEOUT_MS: 30000;

  /**
   * Error codes reported on `SshError.code` (`name = "SshError"`).
   *
   * `"VAEL_SSH_SFTP"` was added in `0.0.0-alpha.2`.
   * `"VAEL_SSH_BUSY"` was added in `0.0.0-alpha.4`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SshErrorCode =
    | "VAEL_SSH_ARGUMENT"
    | "VAEL_SSH_HOST_KEY_REQUIRED"
    | "VAEL_SSH_HOST_KEY"
    | "VAEL_SSH_KNOWN_HOSTS"
    | "VAEL_SSH_AUTH_METHOD"
    | "VAEL_SSH_CREDENTIAL"
    | "VAEL_SSH_AGENT"
    | "VAEL_SSH_CONNECT"
    | "VAEL_SSH_TIMEOUT"
    | "VAEL_SSH_HANDSHAKE"
    | "VAEL_SSH_AUTH"
    | "VAEL_SSH_SESSION"
    | "VAEL_SSH_LIMIT"
    | "VAEL_SSH_CLOSED"
    /** Non-fatal concurrent-operation rejection; connection remains open. @since 0.0.0-alpha.4 */
    | "VAEL_SSH_BUSY"
    | "VAEL_SSH_IO"
    /** SFTP protocol or remote filesystem error. @since 0.0.0-alpha.2 */
    | "VAEL_SSH_SFTP"
    /** In-memory SFTP text read rejected malformed UTF-8. @since 0.0.0-alpha.16 */
    | "VAEL_SSH_INVALID_UTF8"
    | "VAEL_SSH_INTERNAL";

  /**
   * Mandatory host-trust pin: supply **exactly one** of `hostKey` or `knownHosts`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SshHostTrustOptions =
    | {
        /**
         * Explicit SSH-format host public-key wire blob, an OpenSSH `.pub` line
         * (`"<alg> <base64>[ comment]"`), or raw standard base64 (max 16 KiB).
         * Certificate (`*-cert-v01@openssh.com`) and security-key (`sk-*`) host
         * keys cannot be pinned here; use `knownHosts`.
         *
         * @since 0.0.0-alpha.0
         */
        hostKey: Uint8Array | string;
        /** Must be omitted when `hostKey` is provided. @since 0.0.0-alpha.0 */
        knownHosts?: undefined;
      }
    | {
        /** Must be omitted when `knownHosts` is provided. @since 0.0.0-alpha.0 */
        hostKey?: undefined;
        /**
         * In-memory `known_hosts` host-key records.
         *
         * `neotales-ssh 0.0.0-alpha.5` prefers composite PQ host certificates
         * (`ssh-mldsa44-ed25519-cert`, `ssh-mldsa87-p384-cert`) before raw keys
         * during `knownHosts` negotiation. A server that advertises an
         * untrusted composite host certificate therefore fails closed even when
         * a matching raw `ssh-ed25519` line is present in `knownHosts`.
         *
         * @since 0.0.0-alpha.0
         */
        knownHosts: string;
      };

  /**
   * Authentication method: supply **exactly one** of `password`, `privateKey`,
   * or SSH agent (`agent: true` and/or `agentSocket`).
   *
   * @since 0.0.0-alpha.0
   */
  export type SshAuthOptions =
    | {
        /** Password credential. @since 0.0.0-alpha.0 */
        password: string;
        /** Must be omitted for password authentication. @since 0.0.0-alpha.0 */
        privateKey?: undefined;
        /** Must be omitted for password authentication. @since 0.0.0-alpha.0 */
        passphrase?: undefined;
        /** Must be omitted or `false` for password authentication. @since 0.0.0-alpha.0 */
        agent?: false;
        /** Must be omitted for password authentication. @since 0.0.0-alpha.2 */
        agentSocket?: undefined;
      }
    | {
        /**
         * In-memory unencrypted PKCS#8 DER/PEM or OpenSSH (`openssh-key-v1`/PEM)
         * private key bytes.
         *
         * @since 0.0.0-alpha.0
         */
        privateKey: Uint8Array;
        /** Optional passphrase for encrypted `openssh-key-v1` containers only. @since 0.0.0-alpha.0 */
        passphrase?: string;
        /** Must be omitted for key authentication. @since 0.0.0-alpha.0 */
        password?: undefined;
        /** Must be omitted or `false` for key authentication. @since 0.0.0-alpha.0 */
        agent?: false;
        /** Must be omitted for key authentication. @since 0.0.0-alpha.2 */
        agentSocket?: undefined;
      }
    | {
        /**
         * Explicit opt-in to authenticate via the platform SSH agent after
         * host-key verification (tries up to 16 identities).
         *
         * When `agentSocket` is omitted, uses `SSH_AUTH_SOCK` on Unix or the
         * Windows OpenSSH agent named pipe (`\\.\pipe\openssh-ssh-agent`).
         *
         * @since 0.0.0-alpha.0
         */
        agent: true;
        /**
         * Optional explicit Unix socket path or Windows OpenSSH named pipe
         * (`\\.\pipe\openssh-ssh-agent`), max 4096 bytes. Overrides
         * `SSH_AUTH_SOCK` on Unix and the default named pipe on Windows.
         *
         * @since 0.0.0-alpha.2
         */
        agentSocket?: string;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        password?: undefined;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        privateKey?: undefined;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        passphrase?: undefined;
      }
    | {
        /**
         * Optional explicit opt-in to authenticate via the platform SSH agent
         * after host-key verification (tries up to 16 identities).
         *
         * When `agentSocket` is supplied, `agent` may be `true` or omitted;
         * `agent: false` is rejected.
         *
         * @since 0.0.0-alpha.0
         */
        agent?: true;
        /**
         * Explicit Unix socket path or Windows OpenSSH named pipe
         * (`\\.\pipe\openssh-ssh-agent`), max 4096 bytes. Overrides
         * `SSH_AUTH_SOCK` on Unix and the default named pipe on Windows.
         *
         * @since 0.0.0-alpha.2
         */
        agentSocket: string;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        password?: undefined;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        privateKey?: undefined;
        /** Must be omitted for agent authentication. @since 0.0.0-alpha.0 */
        passphrase?: undefined;
      };

  /**
   * Options accepted by `connect(options)` and `connectSync(options)`. Unknown keys throw `TypeError`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SshConnectOptions = {
    /** Remote hostname or IP address. @since 0.0.0-alpha.0 */
    host: string;
    /** Remote TCP port (`1..=65535`, default `22`). @since 0.0.0-alpha.0 */
    port?: number;
    /** SSH username (max 256 bytes). @since 0.0.0-alpha.0 */
    username: string;
    /** Connect/handshake inactivity timeout in ms (`1..=120_000`, default `15_000`). @since 0.0.0-alpha.0 */
    connectTimeoutMs?: number;
    /** Per-command execution timeout in ms (`1..=600_000`, default `30_000`). @since 0.0.0-alpha.0 */
    execTimeoutMs?: number;
    /**
     * SFTP inactivity timeout in ms (`1..=600_000`, default `60_000`).
     * Re-armed on transfer progress. Metadata ops also use it as a wall-clock
     * cap from enqueue. Transfers cannot outlive `600_000` ms from enqueue.
     * @since 0.0.0-alpha.2
     */
    sftpTimeoutMs?: number;
  } & SshHostTrustOptions &
    SshAuthOptions;

  /**
   * Result returned by `SshConnection.exec(command)` and `SshConnection.execSync(command)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SshExecResult {
    /** Captured remote stdout bytes (at most `MAX_OUTPUT_BYTES`). @since 0.0.0-alpha.0 */
    stdout: Uint8Array;
    /** Captured remote stderr bytes (at most `MAX_OUTPUT_BYTES`). @since 0.0.0-alpha.16 */
    stderr: Uint8Array;
    /** Remote exit status code. `128` when the peer sent only `exit-signal`. @since 0.0.0-alpha.0 */
    status: number;
    /**
     * Signal name from an RFC 4254 `exit-signal` request, without a `SIG` prefix.
     * `null` when the peer reported a normal exit status. Signal termination does
     * not close the connection.
     */
    signal: string | null;

    /**
     * Decode the stdout snapshot captured when this result was created, replacing
     * malformed sequences with U+FFFD. Later mutation of `stdout` does not
     * change the value. V8 and Lite both snapshot.
     * @example
     * ```ts
     * import type { SshExecResult } from "vael:ssh";
     * function printOutput(result: SshExecResult) {
     *   console.log(result.text());
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    text(): string;

    /**
     * Decode the stderr snapshot captured when this result was created, replacing
     * malformed sequences with U+FFFD. Later mutation of `stderr` does not
     * change the value. V8 and Lite both snapshot.
     * @example
     * ```ts
     * import type { SshExecResult } from "vael:ssh";
     * function printDiagnostics(result: SshExecResult) {
     *   console.error(result.stderrText());
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    stderrText(): string;
  }

  /**
   * Remote file or directory metadata returned by `SshSftp.stat` / `statSync`
   * and `SshSftp.readDir` / `readDirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpStat {
    /** File size in bytes (`0` when omitted by the server). @since 0.0.0-alpha.2 */
    readonly size: number;
    /** Whether POSIX mode bits indicate a regular file. @since 0.0.0-alpha.2 */
    readonly isFile: boolean;
    /** Whether POSIX mode bits indicate a directory. @since 0.0.0-alpha.2 */
    readonly isDir: boolean;
    /** Whether POSIX mode bits indicate a symbolic link. @since 0.0.0-alpha.2 */
    readonly isSymlink: boolean;
    /** Raw POSIX `st_mode` permissions word when provided by the server, or `null`. @since 0.0.0-alpha.2 */
    readonly permissions: number | null;
    /** Owning user ID when provided by the server, or `null`. @since 0.0.0-alpha.2 */
    readonly uid: number | null;
    /** Owning group ID when provided by the server, or `null`. @since 0.0.0-alpha.2 */
    readonly gid: number | null;
    /** Last access timestamp (Unix seconds) when provided by the server, or `null`. @since 0.0.0-alpha.2 */
    readonly atime: number | null;
    /** Last modification timestamp (Unix seconds) when provided by the server, or `null`. @since 0.0.0-alpha.2 */
    readonly mtime: number | null;
  }

  /**
   * One directory entry returned by `SshSftp.readDir` and `SshSftp.readDirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpDirEntry {
    /** Entry name (excluding `"."` and `".."`). @since 0.0.0-alpha.2 */
    readonly name: string;
    /** Long listing string supplied by the SFTP server. @since 0.0.0-alpha.2 */
    readonly longName: string;
    /** Entry metadata attributes. @since 0.0.0-alpha.2 */
    readonly stat: SftpStat;
  }

  /**
   * Options accepted by `SshSftp.readDir` and `SshSftp.readDirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpReadDirOptions {
    /** Maximum number of directory entries to return (`1..=100_000`, default `100_000`). @since 0.0.0-alpha.2 */
    maxEntries?: number;
  }

  /**
   * Options accepted by `SshSftp.mkdir` and `SshSftp.mkdirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpMkdirOptions {
    /** POSIX permission bits (`0..=0o7777`) applied to the new directory. @since 0.0.0-alpha.2 */
    mode?: number;
  }

  /**
   * Options accepted by `SshSftp.upload` and `SshSftp.uploadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpUploadOptions {
    /** Maximum bytes allowed to transfer (`1..=536_870_912`, default `536_870_912`). An explicit lower `maxBytes` is an opt-in guard. @since 0.0.0-alpha.2 */
    maxBytes?: number;
    /** Whether an existing remote file may be overwritten (default `true`). @since 0.0.0-alpha.2 */
    overwrite?: boolean;
    /** Optional POSIX permission bits (`0..=0o7777`) applied to the remote file. @since 0.0.0-alpha.2 */
    mode?: number;
    /**
     * Whether symbolic links are followed on the local source path (default `false`).
     * This flag does not inspect the remote destination. Upload opens that path
     * directly; SFTP v3 has no `O_NOFOLLOW` and this method does not `lstat` it.
     * @since 0.0.0-alpha.2
     */
    followSymlinks?: boolean;
  }

  /**
   * Options accepted by `SshSftp.download` and `SshSftp.downloadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpDownloadOptions {
    /** Maximum bytes allowed to transfer (`1..=536_870_912`, default `536_870_912`). An explicit lower `maxBytes` is an opt-in guard. @since 0.0.0-alpha.2 */
    maxBytes?: number;
    /** Whether an existing local destination file may be overwritten (default `true`). @since 0.0.0-alpha.2 */
    overwrite?: boolean;
    /**
     * POSIX mode for the downloaded file. Rejected on non-Unix platforms.
     * Remote symlink following is advisory because SFTP v3 has no `O_NOFOLLOW`.
     */
    mode?: number;
    followSymlinks?: boolean;
  }

  /**
   * Summary returned by `SshSftp.upload`, `SshSftp.uploadSync`,
   * `SshSftp.download`, and `SshSftp.downloadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpTransferResult {
    /** Total number of payload bytes transferred. @since 0.0.0-alpha.2 */
    readonly bytesTransferred: number;
  }

  /**
   * Options for in-memory SFTP reads.
   * @since 0.0.0-alpha.16
   */
  export interface SftpReadOptions {
    /** Payload byte limit in `1..=64 MiB` (default 64 MiB), not a bound on total memory. @since 0.0.0-alpha.16 */
    maxBytes?: number;
    /**
     * Whether a remote symbolic link is followed (default `false`, matching `download`).
     * SFTP v3 has no `O_NOFOLLOW`; `false` is an advisory `lstat` refusal.
     */
    followSymlinks?: boolean;
  }

  /**
   * Options for in-memory SFTP writes.
   * @since 0.0.0-alpha.16
   */
  export interface SftpWriteOptions {
    /** Payload byte limit in `1..=64 MiB` (default 64 MiB), not a bound on total memory. @since 0.0.0-alpha.16 */
    maxBytes?: number;
    /** Replace existing contents (default `true`). @since 0.0.0-alpha.16 */
    overwrite?: boolean;
    /** POSIX creation permissions in `0..=0o7777`, subject to server policy. @since 0.0.0-alpha.16 */
    mode?: number;
  }

  /**
   * SFTP v3 client scoped to an authenticated `SshConnection`, providing
   * async worker-pool methods and `*Sync` counterparts.
   *
   * Pre-flight validation errors, `"VAEL_SSH_BUSY"`, and SFTP protocol status
   * operation status errors (`"VAEL_SSH_SFTP"`) leave the parent `SshConnection`
   * open if cleanup succeeds. Unconfirmed handle or channel close and fatal
   * transport, session, or `sftpTimeoutMs` deadline errors close the connection.
   * In-memory file methods resolve paths on the server, including symlinks.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SshSftp {
    /**
     * Read a remote file into memory using the connection's SFTP deadline.
     * @throws {TypeError} rejection for wrong argument types or unsupported options.
     * @throws {RangeError} rejection if `maxBytes` is not an integer in `1..=64 MiB`.
     * @throws {Error} rejection (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), an exceeded byte limit (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * async function readConfig(sftp: SshSftp) {
     *   return await sftp.readFile("config.bin", { maxBytes: 4096 });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    readFile(remotePath: string, options?: SftpReadOptions): Promise<Uint8Array>;

    /**
     * Block while reading a remote file into memory.
     * @throws {TypeError} for wrong argument types or unsupported options.
     * @throws {RangeError} if `maxBytes` is not an integer in `1..=64 MiB`.
     * @throws {Error} (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), an exceeded byte limit (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * function readConfig(sftp: SshSftp) {
     *   return sftp.readFileSync("config.bin", { maxBytes: 4096 });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    readFileSync(remotePath: string, options?: SftpReadOptions): Uint8Array;

    /**
     * Read a remote UTF-8 file into memory without replacing invalid sequences.
     * @throws {TypeError} rejection for wrong argument types or unsupported options.
     * @throws {RangeError} rejection if `maxBytes` is not an integer in `1..=64 MiB`.
     * @throws {Error} rejection (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), an exceeded byte limit (`VAEL_SSH_LIMIT`), invalid file UTF-8 (`VAEL_SSH_INVALID_UTF8`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * async function readConfig(sftp: SshSftp) {
     *   return await sftp.readTextFile("config.toml");
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    readTextFile(remotePath: string, options?: SftpReadOptions): Promise<string>;

    /**
     * Block while reading a remote file and decoding strict UTF-8.
     * @throws {TypeError} for wrong argument types or unsupported options.
     * @throws {RangeError} if `maxBytes` is not an integer in `1..=64 MiB`.
     * @throws {Error} (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), an exceeded byte limit (`VAEL_SSH_LIMIT`), invalid file UTF-8 (`VAEL_SSH_INVALID_UTF8`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * function readConfig(sftp: SshSftp) {
     *   return sftp.readTextFileSync("config.toml");
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    readTextFileSync(remotePath: string, options?: SftpReadOptions): string;

    /**
     * Write a copy of `data` to the remote file without local staging. Not atomic:
     * failure may leave partial data. Success confirms close, not fsync.
     * @throws {TypeError} rejection for wrong argument types, unsupported options, or a detached, out-of-bounds, or shared byte view.
     * @throws {RangeError} rejection for non-integers or values outside `1..=64 MiB` (`maxBytes`) or `0..=0o7777` (`mode`).
     * @throws {Error} rejection (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), data exceeding `maxBytes` (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * async function writeConfig(sftp: SshSftp, data: Uint8Array) {
     *   await sftp.writeFile("config.bin", data, { overwrite: false });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    writeFile(remotePath: string, data: Uint8Array, options?: SftpWriteOptions): Promise<void>;

    /**
     * Block while writing bytes to the remote file. Not atomic: failure may
     * leave partial data. Success confirms close, not fsync.
     * @throws {TypeError} for wrong argument types, unsupported options, or a detached, out-of-bounds, or shared byte view.
     * @throws {RangeError} for non-integers or values outside `1..=64 MiB` (`maxBytes`) or `0..=0o7777` (`mode`).
     * @throws {Error} (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path (`VAEL_SSH_ARGUMENT`), data exceeding `maxBytes` (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * function writeConfig(sftp: SshSftp, data: Uint8Array) {
     *   sftp.writeFileSync("config.bin", data, { overwrite: false });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    writeFileSync(remotePath: string, data: Uint8Array, options?: SftpWriteOptions): void;

    /**
     * Encode UTF-8 and write text to the remote file. Not atomic: failure may
     * leave partial data. Success confirms close, not fsync.
     * @throws {TypeError} rejection for wrong argument types or unsupported options.
     * @throws {RangeError} rejection for non-integers or values outside `1..=64 MiB` (`maxBytes`) or `0..=0o7777` (`mode`).
     * @throws {Error} rejection (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path or invalid Unicode text (`VAEL_SSH_ARGUMENT`), encoded text exceeding `maxBytes` (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * async function writeConfig(sftp: SshSftp) {
     *   await sftp.writeTextFile("config.toml", "enabled = true\n", { mode: 0o600 });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    writeTextFile(remotePath: string, text: string, options?: SftpWriteOptions): Promise<void>;

    /**
     * Block while encoding UTF-8 and writing text to the remote file. Not atomic:
     * failure may leave partial data. Success confirms close, not fsync.
     * @throws {TypeError} for wrong argument types or unsupported options.
     * @throws {RangeError} for non-integers or values outside `1..=64 MiB` (`maxBytes`) or `0..=0o7777` (`mode`).
     * @throws {Error} (`name = "SshError"`) for an empty, NUL-containing, invalid Unicode, or over-4096-UTF-8-byte path or invalid Unicode text (`VAEL_SSH_ARGUMENT`), encoded text exceeding `maxBytes` (`VAEL_SSH_LIMIT`), or an SFTP or connection failure.
     * @example
     * ```ts
     * import type { SshSftp } from "vael:ssh";
     * function writeConfig(sftp: SshSftp) {
     *   sftp.writeTextFileSync("config.toml", "enabled = true\n", { mode: 0o600 });
     * }
     * ```
     * @since 0.0.0-alpha.16
     */
    writeTextFileSync(remotePath: string, text: string, options?: SftpWriteOptions): void;
    /**
     * Asynchronously query metadata (following symbolic links) for a remote path.
     *
     * @param remotePath Remote file or directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @returns Promise resolving to remote metadata attributes.
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const info = await conn.sftp.stat("/etc/os-release");
     * console.log(info.isFile, info.size);
     * ```
     * @since 0.0.0-alpha.4
     */
    stat(remotePath: string): Promise<SftpStat>;

    /**
     * Synchronously query metadata (following symbolic links) for a remote path.
     *
     * @param remotePath Remote file or directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @returns Remote metadata attributes.
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const info = conn.sftp.statSync("/etc/os-release");
     * console.log(info.size);
     * ```
     * @since 0.0.0-alpha.4
     */
    statSync(remotePath: string): SftpStat;

    /**
     * Asynchronously list directory entries at `remotePath` (excluding `"."` and `".."`).
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional directory listing limits.
     * @returns Promise resolving to directory entries and their metadata.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxEntries` is outside `1..=100_000`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const entries = await conn.sftp.readDir("/var/log", { maxEntries: 500 });
     * console.log(entries.map((e) => e.name));
     * ```
     * @since 0.0.0-alpha.4
     */
    readDir(remotePath: string, options?: SftpReadDirOptions): Promise<readonly SftpDirEntry[]>;

    /**
     * Synchronously list directory entries at `remotePath` (excluding `"."` and `".."`).
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional directory listing limits.
     * @returns Array of directory entries and their metadata.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxEntries` is outside `1..=100_000`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const entries = conn.sftp.readDirSync("/tmp");
     * console.log(entries.length);
     * ```
     * @since 0.0.0-alpha.4
     */
    readDirSync(remotePath: string, options?: SftpReadDirOptions): readonly SftpDirEntry[];

    /**
     * Asynchronously create a remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional POSIX directory permissions.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.mode` is outside `0..=0o7777`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * await conn.sftp.mkdir("/tmp/releases", { mode: 0o755 });
     * ```
     * @since 0.0.0-alpha.4
     */
    mkdir(remotePath: string, options?: SftpMkdirOptions): Promise<void>;

    /**
     * Synchronously create a remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional POSIX directory permissions.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.mode` is outside `0..=0o7777`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * conn.sftp.mkdirSync("/tmp/releases", { mode: 0o755 });
     * ```
     * @since 0.0.0-alpha.4
     */
    mkdirSync(remotePath: string, options?: SftpMkdirOptions): void;

    /**
     * Asynchronously remove a remote file or symbolic link at `remotePath`.
     *
     * @param remotePath Remote file or symlink path (non-empty, max 4096 bytes, no NUL bytes).
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * await conn.sftp.remove("/tmp/old-artifact.tar.gz");
     * ```
     * @since 0.0.0-alpha.4
     */
    remove(remotePath: string): Promise<void>;

    /**
     * Synchronously remove a remote file or symbolic link at `remotePath`.
     *
     * @param remotePath Remote file or symlink path (non-empty, max 4096 bytes, no NUL bytes).
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * conn.sftp.removeSync("/tmp/old-artifact.tar.gz");
     * ```
     * @since 0.0.0-alpha.4
     */
    removeSync(remotePath: string): void;

    /**
     * Asynchronously remove an empty remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * await conn.sftp.rmdir("/tmp/empty-staging");
     * ```
     * @since 0.0.0-alpha.4
     */
    rmdir(remotePath: string): Promise<void>;

    /**
     * Synchronously remove an empty remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @throws {TypeError} on wrong arity or non-string `remotePath`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * conn.sftp.rmdirSync("/tmp/empty-staging");
     * ```
     * @since 0.0.0-alpha.4
     */
    rmdirSync(remotePath: string): void;

    /**
     * Asynchronously upload a local file to `remotePath` over SFTP.
     *
     * @param localPath Local source file path.
     * @param remotePath Remote destination file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional transfer size, overwrite, mode, and symlink settings.
     * @returns Promise resolving to transfer summary containing `bytesTransferred`.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxBytes` (`1..=536_870_912`) or `options.mode` (`0..=0o7777`) is out of range.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = await conn.sftp.upload("./app.tar.gz", "/tmp/app.tar.gz", {
     *   overwrite: true,
     *   mode: 0o644,
     * });
     * console.log(res.bytesTransferred);
     * ```
     * @since 0.0.0-alpha.4
     */
    upload(
      localPath: string,
      remotePath: string,
      options?: SftpUploadOptions,
    ): Promise<SftpTransferResult>;

    /**
     * Synchronously upload a local file to `remotePath` over SFTP.
     *
     * @param localPath Local source file path.
     * @param remotePath Remote destination file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional transfer size, overwrite, mode, and symlink settings.
     * @returns Transfer summary containing `bytesTransferred`.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxBytes` (`1..=536_870_912`) or `options.mode` (`0..=0o7777`) is out of range.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = conn.sftp.uploadSync("./app.tar.gz", "/tmp/app.tar.gz", { overwrite: true });
     * console.log(res.bytesTransferred);
     * ```
     * @since 0.0.0-alpha.4
     */
    uploadSync(
      localPath: string,
      remotePath: string,
      options?: SftpUploadOptions,
    ): SftpTransferResult;

    /**
     * Asynchronously download a remote file at `remotePath` to `localPath` over SFTP.
     *
     * @param remotePath Remote source file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param localPath Local destination file path.
     * @param options Optional transfer size and overwrite settings.
     * @returns Promise resolving to transfer summary containing `bytesTransferred`.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxBytes` is outside `1..=536_870_912`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = await conn.sftp.download("/var/log/app.log", "./app.log", { overwrite: true });
     * console.log(res.bytesTransferred);
     * ```
     * @since 0.0.0-alpha.4
     */
    download(
      remotePath: string,
      localPath: string,
      options?: SftpDownloadOptions,
    ): Promise<SftpTransferResult>;

    /**
     * Synchronously download a remote file at `remotePath` to `localPath` over SFTP.
     *
     * @param remotePath Remote source file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param localPath Local destination file path.
     * @param options Optional transfer size and overwrite settings.
     * @returns Transfer summary containing `bytesTransferred`.
     * @throws {TypeError} on wrong arity or invalid argument/option types.
     * @throws {RangeError} when `options.maxBytes` is outside `1..=536_870_912`.
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_ARGUMENT"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SFTP"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = conn.sftp.downloadSync("/var/log/app.log", "./app.log", { overwrite: true });
     * console.log(res.bytesTransferred);
     * ```
     * @since 0.0.0-alpha.4
     */
    downloadSync(
      remotePath: string,
      localPath: string,
      options?: SftpDownloadOptions,
    ): SftpTransferResult;
  }

  /**
   * Authenticated SSH command-execution and SFTP connection returned by
   * `connect(options)` or `connectSync(options)`.
   *
   * Operations serialize per connection (`VAEL_SSH_BUSY` if another operation
   * is already in flight). Calling `close()`, `closeSync()`, or exiting a
   * `using` / `await using` block aborts any in-flight operation immediately.
   * Always dispose connections explicitly via `await using` / `using` or
   * `close()` / `closeSync()` rather than relying on garbage collection; any
   * `exec` / `execSync` failure after a channel is opened (including mid-stream
   * stdout/stderr overflow) or fatal SFTP transport/session failure closes the
   * connection automatically. Pre-flight `command` length checks
   * (`command.length > MAX_COMMAND_BYTES`) return `VAEL_SSH_LIMIT` and leave
   * the connection open.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SshConnection {
    /** Whether this connection is closed and can no longer run commands or SFTP operations. @since 0.0.0-alpha.0 */
    readonly closed: boolean;

    /**
     * SFTP v3 client bound to this connection.
     *
     * @since 0.0.0-alpha.2
     */
    readonly sftp: SshSftp;

    /**
     * Asynchronously execute a single command on the remote host without
     * blocking the JavaScript event loop.
     *
     * @param command UTF-8 string or raw bytes (max `MAX_COMMAND_BYTES`).
     * @returns Promise resolving to separately captured stdout, stderr, and exit status.
     * @throws {TypeError} on wrong arity or invalid `command` type (or detached `Uint8Array`).
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = await conn.exec("id -un");
     * console.log(res.status, res.text().trim());
     * if (res.stderr.length) console.error(res.stderrText());
     * ```
     * @since 0.0.0-alpha.4
     */
    exec(command: string | Uint8Array): Promise<SshExecResult>;

    /**
     * Synchronously execute a single command on the remote host.
     *
     * @param command UTF-8 string or raw bytes (max `MAX_COMMAND_BYTES`).
     * @returns Separately captured stdout, stderr, and exit status.
     * @throws {TypeError} on wrong arity or invalid `command` type (or detached `Uint8Array`).
     * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_CLOSED"`, `"VAEL_SSH_BUSY"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_SESSION"`, `"VAEL_SSH_IO"`, or `"VAEL_SSH_INTERNAL"`.
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * const res = conn.execSync("uname -s");
     * console.log(res.status, res.stdout.byteLength);
     * ```
     * @since 0.0.0-alpha.4
     */
    execSync(command: string | Uint8Array): SshExecResult;

    /**
     * Asynchronously close the underlying socket (aborting any in-flight
     * operation immediately). Idempotent; does not send an SSH disconnect
     * packet.
     *
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * const conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * await conn.close();
     * console.log(conn.closed); // true
     * ```
     * @since 0.0.0-alpha.4
     */
    close(): Promise<void>;

    /**
     * Synchronously close the underlying socket (aborting any in-flight
     * operation immediately). Idempotent; does not send an SSH disconnect
     * packet.
     *
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * const conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * conn.closeSync();
     * console.log(conn.closed); // true
     * ```
     * @since 0.0.0-alpha.4
     */
    closeSync(): void;

    /**
     * Close the connection asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:ssh";
     *
     * await using conn = await connect({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * console.log(conn.closed); // false
     * ```
     * @since 0.0.0-alpha.4
     */
    [Symbol.asyncDispose](): Promise<void>;

    /**
     * Close the connection synchronously when disposed via `using`.
     *
     * @example
     * ```ts
     * import { connectSync } from "vael:ssh";
     *
     * using conn = connectSync({
     *   host: "127.0.0.1",
     *   username: "deploy",
     *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
     *   agent: true,
     * });
     * console.log(conn.closed); // false
     * ```
     * @since 0.0.0-alpha.4
     */
    [Symbol.dispose](): void;
  }

  /**
   * Asynchronously dial, verify host identity, authenticate, and return an
   * `SshConnection` without blocking the V8 event loop.
   *
   * Never reads `ssh_config`, identity files, or `~/.ssh/known_hosts`.
   *
   * @param options Connection, mandatory host-trust, and authentication options.
   * @returns Promise resolving to an authenticated `SshConnection` handle.
   * @throws {TypeError} on wrong arity, unknown option keys, or invalid option types.
   * @throws {RangeError} when `port` (`1..=65535`) or timeout fields (`connectTimeoutMs`, `execTimeoutMs`, `sftpTimeoutMs`) are out of range.
   * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_HOST_KEY_REQUIRED"`, `"VAEL_SSH_HOST_KEY"`, `"VAEL_SSH_KNOWN_HOSTS"`, `"VAEL_SSH_AUTH_METHOD"`, `"VAEL_SSH_CREDENTIAL"`, `"VAEL_SSH_AGENT"`, `"VAEL_SSH_CONNECT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_HANDSHAKE"`, `"VAEL_SSH_AUTH"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_IO"`, `"VAEL_SSH_ARGUMENT"`, or `"VAEL_SSH_INTERNAL"`.
   * @example
   * ```ts
   * import { connect } from "vael:ssh";
   *
   * await using conn = await connect({
   *   host: "127.0.0.1",
   *   port: 2222,
   *   username: "deploy",
   *   knownHosts: "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
   *   agent: true,
   * });
   * console.log((await conn.exec("uptime")).status);
   * ```
   * @example
   * ```ts
   * import { readFile } from "vael:fs";
   * import { connect } from "vael:ssh";
   *
   * await using conn = await connect({
   *   host: "10.0.0.15",
   *   username: "ci",
   *   hostKey: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleOnlyNotARealKey comment",
   *   privateKey: readFile("./id_ed25519"),
   *   connectTimeoutMs: 5_000,
   * });
   * console.log((await conn.sftp.stat("/etc/hostname")).size);
   * ```
   * @since 0.0.0-alpha.4
   */
  export function connect(options: SshConnectOptions): Promise<SshConnection>;

  /**
   * Synchronously dial, verify host identity, authenticate, and return an
   * `SshConnection`.
   *
   * Never reads `ssh_config`, identity files, or `~/.ssh/known_hosts`.
   *
   * @param options Connection, mandatory host-trust, and authentication options.
   * @returns Authenticated `SshConnection` handle.
   * @throws {TypeError} on wrong arity, unknown option keys, or invalid option types.
   * @throws {RangeError} when `port` (`1..=65535`) or timeout fields (`connectTimeoutMs`, `execTimeoutMs`, `sftpTimeoutMs`) are out of range.
   * @throws {Error} (`name = "SshError"`) with `code` `"VAEL_SSH_HOST_KEY_REQUIRED"`, `"VAEL_SSH_HOST_KEY"`, `"VAEL_SSH_KNOWN_HOSTS"`, `"VAEL_SSH_AUTH_METHOD"`, `"VAEL_SSH_CREDENTIAL"`, `"VAEL_SSH_AGENT"`, `"VAEL_SSH_CONNECT"`, `"VAEL_SSH_TIMEOUT"`, `"VAEL_SSH_HANDSHAKE"`, `"VAEL_SSH_AUTH"`, `"VAEL_SSH_LIMIT"`, `"VAEL_SSH_IO"`, `"VAEL_SSH_ARGUMENT"`, or `"VAEL_SSH_INTERNAL"`.
   * @example
   * ```ts
   * import { connectSync } from "vael:ssh";
   *
   * using conn = connectSync({
   *   host: "127.0.0.1",
   *   username: "deploy",
   *   knownHosts: "127.0.0.1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
   *   agentSocket: "/run/user/1000/ssh-agent.sock",
   * });
   * console.log(conn.execSync("hostname").status);
   * ```
   * @example
   * ```ts
   * import { readFile } from "vael:fs";
   * import { connectSync } from "vael:ssh";
   *
   * using conn = connectSync({
   *   host: "10.0.0.15",
   *   username: "ci",
   *   knownHosts: "10.0.0.15 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
   *   privateKey: readFile("./id_ed25519"),
   * });
   * console.log(conn.sftp.readDirSync("/tmp").length);
   * ```
   * @since 0.0.0-alpha.4
   */
  export function connectSync(options: SshConnectOptions): SshConnection;
}
