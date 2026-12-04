/**
 * Synchronous SSH command execution and native SFTP (`conn.sftp.*`) with
 * mandatory host-key verification (`vjs-lite` profile).
 *
 * Available in the `vjs-lite` (`vaeljs-lite`) runtime. Exposes the synchronous
 * `connectSync`, `execSync`, `closeSync`, `[Symbol.dispose]()`, and
 * `conn.sftp.*Sync` APIs; worker-thread async APIs (`connect`, `exec`, `close`,
 * `conn.sftp.stat`, etc.) are only available in `vjs` (`vaeljs`).
 *
 * Enforces explicit host-key pinning via `hostKey` or in-memory `knownHosts`,
 * supports password, in-memory private-key, and explicit SSH agent
 * authentication (including `agentSocket` for Unix sockets and Windows OpenSSH
 * named pipes such as `\\.\pipe\openssh-ssh-agent`), and never reads user
 * `~/.ssh/` configuration or identity files.
 *
 * @example
 * ```ts
 * import { connectSync } from "vael:ssh";
 *
 * using conn = connectSync({
 *   host: "127.0.0.1",
 *   port: 2222,
 *   username: "deploy",
 *   knownHosts: "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
 *   agent: true,
 * });
 * const res = conn.execSync("uname -a");
 * console.log(res.status, res.stdout.byteLength);
 * const entries = conn.sftp.readDirSync("/tmp");
 * console.log(entries.length);
 * ```
 *
 * @since 0.0.0-alpha.4
 */
declare module "vael:ssh" {
  /**
   * Maximum command byte length accepted by `SshConnection.execSync` (64 KiB).
   *
   * @since 0.0.0-alpha.0
   */
  export const MAX_COMMAND_BYTES: 65536;

  /**
   * Maximum captured stdout byte length returned by `SshConnection.execSync` (8 MiB).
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
    | "VAEL_SSH_INTERNAL";

  /**
   * Mandatory host-trust pin: supply **exactly one** of `hostKey` or `knownHosts`.
   *
   * @since 0.0.0-alpha.0
   */
  export type SshHostTrustOptions =
    | {
        /** Explicit SSH-format Ed25519 host public-key blob. @since 0.0.0-alpha.0 */
        hostKey: Uint8Array;
        /** Must be omitted when `hostKey` is provided. @since 0.0.0-alpha.0 */
        knownHosts?: undefined;
      }
    | {
        /** Must be omitted when `knownHosts` is provided. @since 0.0.0-alpha.0 */
        hostKey?: undefined;
        /** In-memory `known_hosts` host-key records. @since 0.0.0-alpha.0 */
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
         * @since 0.0.0-alpha.0
         */
        agent: true;
        /**
         * Optional explicit Unix socket path or Windows OpenSSH named pipe
         * (`\\.\pipe\openssh-ssh-agent`), max 4096 bytes.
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
         * @since 0.0.0-alpha.0
         */
        agent?: true;
        /**
         * Explicit Unix socket path or Windows OpenSSH named pipe
         * (`\\.\pipe\openssh-ssh-agent`), max 4096 bytes.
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
   * Options accepted by `connectSync(options)`. Unknown keys throw `TypeError`.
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
    /** Per-operation SFTP timeout in ms (`1..=600_000`, default `60_000`). @since 0.0.0-alpha.2 */
    sftpTimeoutMs?: number;
  } & SshHostTrustOptions &
    SshAuthOptions;

  /**
   * Result returned by `SshConnection.execSync(command)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SshExecResult {
    /** Captured remote stdout bytes (at most `MAX_OUTPUT_BYTES`). Remote stderr is discarded. @since 0.0.0-alpha.0 */
    stdout: Uint8Array;
    /** Remote exit status code. @since 0.0.0-alpha.0 */
    status: number;
  }

  /**
   * Remote file or directory metadata returned by `SshSftp.statSync` and
   * `SshSftp.readDirSync`.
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
   * One directory entry returned by `SshSftp.readDirSync`.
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
   * Options accepted by `SshSftp.readDirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpReadDirOptions {
    /** Maximum number of directory entries to return (`1..=100_000`, default `100_000`). @since 0.0.0-alpha.2 */
    maxEntries?: number;
  }

  /**
   * Options accepted by `SshSftp.mkdirSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpMkdirOptions {
    /** POSIX permission bits (`0..=0o7777`) applied to the new directory. @since 0.0.0-alpha.2 */
    mode?: number;
  }

  /**
   * Options accepted by `SshSftp.uploadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpUploadOptions {
    /** Maximum bytes allowed to transfer (`1..=536_870_912`, default `67_108_864`). @since 0.0.0-alpha.2 */
    maxBytes?: number;
    /** Whether an existing remote file may be overwritten (default `true`). @since 0.0.0-alpha.2 */
    overwrite?: boolean;
    /** Optional POSIX permission bits (`0..=0o7777`) applied to the remote file. @since 0.0.0-alpha.2 */
    mode?: number;
    /** Whether symbolic links are followed on the local source path (default `false`). @since 0.0.0-alpha.2 */
    followSymlinks?: boolean;
  }

  /**
   * Options accepted by `SshSftp.downloadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpDownloadOptions {
    /** Maximum bytes allowed to transfer (`1..=536_870_912`, default `67_108_864`). @since 0.0.0-alpha.2 */
    maxBytes?: number;
    /** Whether an existing local destination file may be overwritten (default `true`). @since 0.0.0-alpha.2 */
    overwrite?: boolean;
  }

  /**
   * Summary returned by `SshSftp.uploadSync` and `SshSftp.downloadSync`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SftpTransferResult {
    /** Total number of payload bytes transferred. @since 0.0.0-alpha.2 */
    readonly bytesTransferred: number;
  }

  /**
   * Synchronous SFTP v3 client scoped to an authenticated `SshConnection`.
   *
   * Pre-flight validation errors, `"VAEL_SSH_BUSY"`, and SFTP protocol status
   * errors (`"VAEL_SSH_SFTP"`) leave the parent `SshConnection` open. Fatal
   * transport, session, or `sftpTimeoutMs` deadline errors close the connection.
   *
   * @since 0.0.0-alpha.4
   */
  export interface SshSftp {
    /**
     * Synchronously query metadata (following symbolic links) for a remote path.
     *
     * @param remotePath Remote file or directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @returns Remote metadata attributes.
     * @since 0.0.0-alpha.4
     */
    statSync(remotePath: string): SftpStat;

    /**
     * Synchronously list directory entries at `remotePath` (excluding `"."` and `".."`).
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional directory listing limits.
     * @returns Array of directory entries and their metadata.
     * @since 0.0.0-alpha.4
     */
    readDirSync(remotePath: string, options?: SftpReadDirOptions): readonly SftpDirEntry[];

    /**
     * Synchronously create a remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional POSIX directory permissions.
     * @since 0.0.0-alpha.4
     */
    mkdirSync(remotePath: string, options?: SftpMkdirOptions): void;

    /**
     * Synchronously remove a remote file or symbolic link at `remotePath`.
     *
     * @param remotePath Remote file or symlink path (non-empty, max 4096 bytes, no NUL bytes).
     * @since 0.0.0-alpha.4
     */
    removeSync(remotePath: string): void;

    /**
     * Synchronously remove an empty remote directory at `remotePath`.
     *
     * @param remotePath Remote directory path (non-empty, max 4096 bytes, no NUL bytes).
     * @since 0.0.0-alpha.4
     */
    rmdirSync(remotePath: string): void;

    /**
     * Synchronously upload a local file to `remotePath` over SFTP.
     *
     * @param localPath Local source file path.
     * @param remotePath Remote destination file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param options Optional transfer size, overwrite, mode, and symlink settings.
     * @returns Transfer summary containing `bytesTransferred`.
     * @since 0.0.0-alpha.4
     */
    uploadSync(
      localPath: string,
      remotePath: string,
      options?: SftpUploadOptions,
    ): SftpTransferResult;

    /**
     * Synchronously download a remote file at `remotePath` to `localPath` over SFTP.
     *
     * @param remotePath Remote source file path (non-empty, max 4096 bytes, no NUL bytes).
     * @param localPath Local destination file path.
     * @param options Optional transfer size and overwrite settings.
     * @returns Transfer summary containing `bytesTransferred`.
     * @since 0.0.0-alpha.4
     */
    downloadSync(
      remotePath: string,
      localPath: string,
      options?: SftpDownloadOptions,
    ): SftpTransferResult;
  }

  /**
   * Synchronous, authenticated SSH command-execution and SFTP connection
   * returned by `connectSync(options)`.
   *
   * Operations serialize per connection (`"VAEL_SSH_BUSY"` if another operation
   * is already in flight). Calling `closeSync()` or exiting a `using` block
   * closes the underlying socket immediately without sending a graceful SSH
   * disconnect packet. Always dispose connections explicitly via `using` or
   * `closeSync()` rather than relying on garbage collection; any `execSync`
   * failure (other than pre-flight validation) or fatal SFTP transport/session
   * failure closes the connection automatically.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SshConnection {
    /** Whether this connection is closed and can no longer run commands or SFTP operations. @since 0.0.0-alpha.0 */
    readonly closed: boolean;

    /**
     * Synchronous SFTP v3 client bound to this connection.
     *
     * @since 0.0.0-alpha.2
     */
    readonly sftp: SshSftp;

    /**
     * Synchronously execute a single command on the remote host.
     *
     * @param command UTF-8 string or raw bytes (max `MAX_COMMAND_BYTES`).
     * @returns `{ stdout, status }` result from the remote command.
     * @since 0.0.0-alpha.4
     */
    execSync(command: string | Uint8Array): SshExecResult;

    /**
     * Synchronously close the underlying socket. Idempotent; does not send an
     * SSH disconnect message.
     *
     * @since 0.0.0-alpha.4
     */
    closeSync(): void;

    /**
     * Close the connection synchronously when disposed via `using`.
     *
     * @since 0.0.0-alpha.4
     */
    [Symbol.dispose](): void;
  }

  /**
   * Synchronously dial, verify host identity, authenticate, and return an
   * `SshConnection`.
   *
   * Never reads `ssh_config`, identity files, or `~/.ssh/known_hosts`.
   *
   * @param options Connection, mandatory host-trust, and authentication options.
   * @returns Authenticated `SshConnection` handle.
   * @since 0.0.0-alpha.4
   */
  export function connectSync(options: SshConnectOptions): SshConnection;
}
