/**
 * Node-compatible merged constants (`node:constants`).
 *
 * Flattens `os.constants` (errno, signals, priority, dlopen), `fs.constants`,
 * and `crypto.constants` into one object, matching Node's `node:constants`.
 *
 * @example
 * ```ts
 * import constants from "node:constants";
 *
 * console.log(constants.ENOENT, constants.SIGHUP, constants.F_OK);
 * ```
 *
 * @since 0.0.0-alpha.13
 */
declare module "node:constants" {
  export const UV_UDP_REUSEADDR: number;
  export const SIGHUP: number;
  export const SIGINT: number;
  export const SIGQUIT: number;
  export const SIGILL: number;
  export const SIGTRAP: number;
  export const SIGABRT: number;
  export const SIGBUS: number;
  export const SIGFPE: number;
  export const SIGKILL: number;
  export const SIGUSR1: number;
  export const SIGSEGV: number;
  export const SIGUSR2: number;
  export const SIGPIPE: number;
  export const SIGALRM: number;
  export const SIGTERM: number;
  export const SIGCHLD: number;
  export const SIGCONT: number;
  export const SIGSTOP: number;
  export const SIGTSTP: number;
  export const EPERM: number;
  export const ENOENT: number;
  export const ESRCH: number;
  export const EINTR: number;
  export const EIO: number;
  export const ENXIO: number;
  export const E2BIG: number;
  export const ENOEXEC: number;
  export const EBADF: number;
  export const ECHILD: number;
  export const EAGAIN: number;
  export const ENOMEM: number;
  export const EACCES: number;
  export const EFAULT: number;
  export const EBUSY: number;
  export const EEXIST: number;
  export const EXDEV: number;
  export const ENODEV: number;
  export const ENOTDIR: number;
  export const EISDIR: number;
  export const EINVAL: number;
  export const ENFILE: number;
  export const EMFILE: number;
  export const ENOTTY: number;
  export const EFBIG: number;
  export const ENOSPC: number;
  export const ESPIPE: number;
  export const EROFS: number;
  export const EPIPE: number;
  export const ERANGE: number;
  export const ENOSYS: number;
  export const ENOTEMPTY: number;
  export const ELOOP: number;
  export const ETIMEDOUT: number;
  export const ECONNREFUSED: number;
  export const PRIORITY_LOW: number;
  export const PRIORITY_BELOW_NORMAL: number;
  export const PRIORITY_NORMAL: number;
  export const PRIORITY_ABOVE_NORMAL: number;
  export const PRIORITY_HIGH: number;
  export const PRIORITY_HIGHEST: number;
  export const RTLD_LAZY: number;
  export const RTLD_NOW: number;
  export const RTLD_GLOBAL: number;
  export const RTLD_LOCAL: number;
  export const F_OK: number;
  export const R_OK: number;
  export const W_OK: number;
  export const X_OK: number;
  export const COPYFILE_EXCL: number;
  export const COPYFILE_FICLONE: number;
  export const COPYFILE_FICLONE_FORCE: number;
  export const OPENSSL_VERSION_NUMBER: number;
  export const SSL_OP_ALL: number;
  export const SSL_OP_NO_SSLv2: number;
  export const SSL_OP_NO_SSLv3: number;
  export const SSL_OP_NO_TLSv1: number;
  export const SSL_OP_NO_TLSv1_1: number;
  export const SSL_OP_NO_TLSv1_2: number;
  export const SSL_OP_NO_TLSv1_3: number;
  export const RSA_PKCS1_PADDING: number;
  export const RSA_PKCS1_OAEP_PADDING: number;
  export const RSA_PKCS1_PSS_PADDING: number;
  export const RSA_PSS_SALTLEN_DIGEST: number;
  export const RSA_PSS_SALTLEN_MAX_SIGN: number;
  export const RSA_PSS_SALTLEN_AUTO: number;
  export const POINT_CONVERSION_COMPRESSED: number;
  export const POINT_CONVERSION_UNCOMPRESSED: number;
  export const defaultCoreCipherList: string;
  export const defaultCipherList: string;

  /**
   * Default export of the merged constants object.
   *
   */
  const _default: {
    UV_UDP_REUSEADDR: number;
    SIGHUP: number;
    SIGINT: number;
    SIGQUIT: number;
    SIGILL: number;
    SIGTRAP: number;
    SIGABRT: number;
    SIGBUS: number;
    SIGFPE: number;
    SIGKILL: number;
    SIGUSR1: number;
    SIGSEGV: number;
    SIGUSR2: number;
    SIGPIPE: number;
    SIGALRM: number;
    SIGTERM: number;
    SIGCHLD: number;
    SIGCONT: number;
    SIGSTOP: number;
    SIGTSTP: number;
    EPERM: number;
    ENOENT: number;
    ESRCH: number;
    EINTR: number;
    EIO: number;
    ENXIO: number;
    E2BIG: number;
    ENOEXEC: number;
    EBADF: number;
    ECHILD: number;
    EAGAIN: number;
    ENOMEM: number;
    EACCES: number;
    EFAULT: number;
    EBUSY: number;
    EEXIST: number;
    EXDEV: number;
    ENODEV: number;
    ENOTDIR: number;
    EISDIR: number;
    EINVAL: number;
    ENFILE: number;
    EMFILE: number;
    ENOTTY: number;
    EFBIG: number;
    ENOSPC: number;
    ESPIPE: number;
    EROFS: number;
    EPIPE: number;
    ERANGE: number;
    ENOSYS: number;
    ENOTEMPTY: number;
    ELOOP: number;
    ETIMEDOUT: number;
    ECONNREFUSED: number;
    PRIORITY_LOW: number;
    PRIORITY_BELOW_NORMAL: number;
    PRIORITY_NORMAL: number;
    PRIORITY_ABOVE_NORMAL: number;
    PRIORITY_HIGH: number;
    PRIORITY_HIGHEST: number;
    RTLD_LAZY: number;
    RTLD_NOW: number;
    RTLD_GLOBAL: number;
    RTLD_LOCAL: number;
    F_OK: number;
    R_OK: number;
    W_OK: number;
    X_OK: number;
    COPYFILE_EXCL: number;
    COPYFILE_FICLONE: number;
    COPYFILE_FICLONE_FORCE: number;
    OPENSSL_VERSION_NUMBER: number;
    SSL_OP_ALL: number;
    SSL_OP_NO_SSLv2: number;
    SSL_OP_NO_SSLv3: number;
    SSL_OP_NO_TLSv1: number;
    SSL_OP_NO_TLSv1_1: number;
    SSL_OP_NO_TLSv1_2: number;
    SSL_OP_NO_TLSv1_3: number;
    RSA_PKCS1_PADDING: number;
    RSA_PKCS1_OAEP_PADDING: number;
    RSA_PKCS1_PSS_PADDING: number;
    RSA_PSS_SALTLEN_DIGEST: number;
    RSA_PSS_SALTLEN_MAX_SIGN: number;
    RSA_PSS_SALTLEN_AUTO: number;
    POINT_CONVERSION_COMPRESSED: number;
    POINT_CONVERSION_UNCOMPRESSED: number;
    defaultCoreCipherList: string;
    defaultCipherList: string;
  };
  export default _default;
}
