//! Native `node:*` compatibility module bindings for QuickJS.
//!
//! All pure logic lives in [`vaeljs_node_core`]; this module wires synchronous
//! and `HostReactor`-backed asynchronous QuickJS host functions into
//! [`vaeljs_node_core::NODE_COMPAT_CORE_FACTORY_SOURCE`], stores the resulting
//! module objects in context-local [`NodeCompatState`] userdata, and serves the
//! Lite-supported `node:*` modules via raw `JS_NewCModule` registration. Networking
//! groups are available on native targets only;
//! `node:readline`, `node:readline/promises`, and `node:async_hooks` are pure
//! JavaScript and shared with the V8 runtime.

use std::cell::RefCell;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::IsTerminal as _;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Condvar;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, SystemTime};

use rquickjs::{
    Array, Ctx, Exception, Function, JsLifetime, Object, Persistent, Promise, Result,
    String as JsString, TypedArray, Value,
    function::{Opt, Rest},
    object::Property,
    qjs,
};
use vaeljs_node_core::buffer::{
    Base64BoundedDecoder, Encoding, MAX_DECODE_INPUT_BYTES, MAX_STRING_LENGTH,
    base64_bounded_scan_budget, byte_length as buf_byte_length, decode as buf_decode,
    is_ascii as buf_is_ascii, is_utf8 as buf_is_utf8, try_encode as buf_try_encode, utf16le_units,
};
use vaeljs_node_core::child_process::{
    ChildBufferReservation, DEFAULT_MAX_BUFFER, MAX_MAX_BUFFER, SpawnOptions, SpawnOutput,
    StdioMode, spawn_sync, spawn_sync_with_budget,
};
use vaeljs_node_core::crypto::Zeroizing;
use vaeljs_node_core::crypto::cipher::{
    CipherBudget, CipherDirection, CipherError, CipherErrorCode, CipherLimits, CipherTable,
    MAX_OPEN_CIPHER_BYTES, SymmetricAlgorithm,
};
use vaeljs_node_core::crypto::envelope::{EnvelopeErrorCode, random_bytes, random_int};
use vaeljs_node_core::crypto::hash::{
    DigestTable, HashAlgorithm, HashErrorCode, HmacAlgorithm, OutputEncoding,
};
use vaeljs_node_core::crypto::hkdf::{HkdfError, HkdfErrorCode, hkdf as core_hkdf};
use vaeljs_node_core::crypto::password::pbkdf2_zeroizing as core_pbkdf2_zeroizing;
use vaeljs_node_core::crypto::scrypt::{
    ScryptError, ScryptErrorCode, scrypt_derive as core_scrypt_derive,
};
use vaeljs_node_core::fs::{
    CopyOptions, CpOptions, DirEntry, FdTable, FileInfo, FsError, FsErrorCode, FsNativeWatch,
    FsStatFs, ReadOptions, RemoveOptions, SymlinkKind, WriteOptions, access, chmod,
    chmod_checked_nofollow, chown, chown_checked_nofollow, copy_file, copy_file_checked_nofollow,
    cp, exists, lchmod, lchown, link, link_checked_nofollow, lstat, lutimes,
    mkdir_checked_nofollow, mkdir_with_mode, open_flag_constants, parse_open_flags, read_dir,
    read_dir_checked_nofollow, read_dir_recursive, read_dir_recursive_checked_nofollow, read_file,
    read_file_checked_nofollow, readlink, realpath, remove, remove_checked_nofollow, rename,
    rename_checked_nofollow, stat, stat_checked_nofollow, statfs, symlink,
    symlink_checked_nofollow, truncate, truncate_checked_nofollow, unlink_checked_nofollow, utimes,
    utimes_checked_nofollow, write_file_checked_nofollow, write_file_with_creation_mode,
};
#[cfg(all(feature = "npm", not(target_arch = "wasm32")))]
use vaeljs_node_core::helpers::NPM_VIRTUAL_AGGREGATE_READ_BYTES;
use vaeljs_node_core::helpers::{
    DEFAULT_MAX_FS_READ_BYTES, fs_error_code_str, mkdtemp, mkdtemp_checked, mkstemp,
    mkstemp_checked, node_error_code_str, random_uuid, timing_safe_equal,
};
use vaeljs_node_core::os::{
    arch as os_arch, available_parallelism, cpu_infos as os_cpu_infos, cpus_count, dev_null,
    endianness, eol, freemem as os_freemem, get_priority as os_get_priority, homedir,
    homedir_with_lookup, hostname, loadavg as os_loadavg, machine,
    network_interfaces_grouped as os_network_interfaces_grouped, os_type, platform as os_platform,
    release as os_release, set_priority as os_set_priority, tmpdir, tmpdir_with_lookup,
    totalmem as os_totalmem, uptime as os_uptime, user_info as os_user_info, version as os_version,
};
use vaeljs_node_core::path::{
    MAX_AGGREGATE_PATH_BYTES, MAX_SINGLE_PATH_BYTES, ParsedPath, Style, basename, delimiter,
    dirname, extname, format, is_absolute, join, matches_glob, normalize, parse,
    relative_with_cwd_and_env, resolve_with_env_lookup, sep, to_namespaced_path_with_cwd_and_env,
};
use vaeljs_node_core::process::{
    chdir, constrained_memory as process_constrained_memory, cwd, egid as process_egid,
    env_entries, env_get, euid as process_euid, exec_path, gid as process_gid,
    groups as process_groups, hrtime_nanos, hrtime_parts,
    identity_available as process_identity_available, initgroups as process_initgroups,
    kill as process_kill_fn, pid, ppid as process_ppid, resident_bytes as process_resident_bytes,
    resource_usage as process_resource_usage, setegid as process_setegid,
    seteuid as process_seteuid, setgid as process_setgid, setgid_by_name as process_setgid_by_name,
    setgroups as process_setgroups, setuid as process_setuid,
    setuid_by_name as process_setuid_by_name, thread_cpu_times as process_thread_cpu_times,
    uid as process_uid, umask_for_role as process_umask_for_role_fn, write_stderr, write_stdout,
};
use vaeljs_node_core::tty::isatty as tty_isatty;
use vaeljs_node_core::url::{
    domain_to_ascii, domain_to_unicode, file_url_to_path_bytes_with_windows,
    file_url_to_path_with_windows, path_to_file_url_with_windows,
};
use vaeljs_node_core::zlib::{
    CompressOptions, InflateOptions, ZlibStreamKind, ZlibStreamOptions, ZlibStreamTable,
    brotli_compress_with as zlib_brotli_compress_with,
    brotli_decompress_with_consumed as zlib_brotli_decompress_with_consumed, crc32 as zlib_crc32,
    deflate_raw_with as zlib_deflate_raw_with, deflate_with as zlib_deflate_with,
    gunzip_with_consumed as zlib_gunzip_with_consumed, gzip_with as zlib_gzip_with,
    inflate_raw_with_consumed as zlib_inflate_raw_with_consumed,
    inflate_with_consumed as zlib_inflate_with_consumed,
    unzip_with_consumed as zlib_unzip_with_consumed, zstd_compress_with as zlib_zstd_compress_with,
    zstd_decompress_with_consumed as zlib_zstd_decompress_with_consumed,
};
use vaeljs_node_core::{NodeCoreError, NodeCoreErrorCode};
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
use vaeljs_std::fetch::{
    DEFAULT_TIMEOUT, FetchBody, FetchBodyReader, FetchCancelToken, FetchError, FetchMemoryBudget,
    FetchOptions, MAX_REQUEST_BODY_BYTES, MAX_REQUEST_HEADER_BYTES, MAX_REQUEST_HEADERS,
    RedirectPolicy, fetch_stream_open_with_budget,
};

use crate::native::{freeze_native, make_coded_error, set_null_proto};
use crate::native::{
    own_array_element, throw_coded_error, throw_coded_type_error, with_two_uint8_array_bytes,
    with_uint8_array_bytes, with_uint8_array_bytes_mut, with_uint8_array_bytes_non_shared,
};
use crate::runtime::ProcessExitState;

fn errno_code_str(raw: Option<i32>) -> &'static str {
    match raw {
        Some(1) => "EPERM",
        Some(2) => "ENOENT",
        Some(3) => "ESRCH",
        Some(4) => "EINTR",
        Some(5) => "EIO",
        Some(11) => "EAGAIN",
        Some(13) => "EACCES",
        Some(22) => "EINVAL",
        _ => "EIO",
    }
}

fn throw_errno_error<'js>(
    ctx: &Ctx<'js>,
    err: vaeljs_node_core::NodeCoreError,
    context: &str,
) -> rquickjs::Error {
    use vaeljs_node_core::NodeCoreError;
    let source = match &err {
        NodeCoreError::PermissionDenied { source }
        | NodeCoreError::NotFound { source }
        | NodeCoreError::Io { source, .. } => Some(source),
        _ => None,
    };
    if let Some(source) = source {
        let code = errno_code_str(source.raw_os_error());
        return throw_with_code(
            ctx,
            Some("Error"),
            Some(code),
            &format!("{context}: {source}"),
        );
    }
    throw_core_error(ctx, err)
}

/// Clears any pending QuickJS exception without formatting it.
pub(super) fn clear_pending_exception(ctx: &Ctx<'_>) {
    if ctx.has_exception() {
        let _ = ctx.catch();
    }
}

const MAX_CHILD_ARGS: usize = 4096;
const MAX_CHILD_ENV: usize = 4096;
const MAX_OPEN_LITE_CIPHERS: usize = 1024;
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

const PATH_EXPORTS: &[&str] = &[
    "sep",
    "delimiter",
    "join",
    "resolve",
    "normalize",
    "relative",
    "dirname",
    "basename",
    "extname",
    "parse",
    "format",
    "isAbsolute",
    "matchesGlob",
    "toNamespacedPath",
    "_makeLong",
    "posix",
    "win32",
];

const OS_EXPORTS: &[&str] = &[
    "platform",
    "arch",
    "EOL",
    "homedir",
    "tmpdir",
    "hostname",
    "cpus",
    "endianness",
    "type",
    "machine",
    "availableParallelism",
    "release",
    "devNull",
    "constants",
    "userInfo",
    "networkInterfaces",
    "totalmem",
    "freemem",
    "uptime",
    "loadavg",
    "version",
    "getPriority",
    "setPriority",
];

#[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
const SQLITE_EXPORTS: &[&str] = &[
    "Database",
    "DatabaseSync",
    "Session",
    "SQLTagStore",
    "Statement",
    "StatementSync",
    "backup",
    "constants",
];

const PROCESS_EXPORTS: &[&str] = &[
    "argv",
    "cwd",
    "dlopen",
    "chdir",
    "env",
    "exit",
    "exitCode",
    "platform",
    "arch",
    "pid",
    "getuid",
    "geteuid",
    "getgid",
    "getegid",
    "getgroups",
    "version",
    "versions",
    "features",
    "hrtime",
    "stdin",
    "stdout",
    "stderr",
    "argv0",
    "execPath",
    "execArgv",
    "nextTick",
    "uptime",
    "on",
    "once",
    "off",
    "emit",
    "addListener",
    "removeListener",
    "removeAllListeners",
    "listeners",
    "listenerCount",
    "getBuiltinModule",
    "sourceMapsEnabled",
    "setSourceMapsEnabled",
    "emitWarning",
    "ppid",
    "umask",
    "memoryUsage",
    "cpuUsage",
    "resourceUsage",
    "threadCpuUsage",
    "availableMemory",
    "constrainedMemory",
    "release",
    "config",
    "allowedNodeEnvironmentFlags",
    "title",
    "kill",
    "abort",
    "reallyExit",
    "openStdin",
    "loadEnvFile",
    "hasUncaughtExceptionCaptureCallback",
    "setUncaughtExceptionCaptureCallback",
    "addUncaughtExceptionCaptureCallback",
    "getActiveResourcesInfo",
    "debugPort",
    "binding",
    "execve",
    "moduleLoadList",
    "ref",
    "unref",
    "channel",
    "permission",
    "report",
    "setuid",
    "seteuid",
    "setgid",
    "setegid",
    "setgroups",
    "initgroups",
    "prependListener",
    "prependOnceListener",
    "rawListeners",
];

const FS_EXPORTS: &[&str] = &[
    "readFileSync",
    "writeFileSync",
    "appendFileSync",
    "existsSync",
    "statSync",
    "lstatSync",
    "readdirSync",
    "utimesSync",
    "mkdirSync",
    "rmSync",
    "rmdirSync",
    "Dirent",
    "unlinkSync",
    "renameSync",
    "copyFileSync",
    "realpathSync",
    "mkdtempSync",
    "openSync",
    "open",
    "readSync",
    "read",
    "writeSync",
    "write",
    "closeSync",
    "close",
    "fstatSync",
    "fstat",
    "fsyncSync",
    "fsync",
    "ftruncateSync",
    "ftruncate",
    "truncateSync",
    "truncate",
    "accessSync",
    "symlinkSync",
    "symlink",
    "readlinkSync",
    "readlink",
    "chmodSync",
    "chmod",
    "cpSync",
    "cp",
    #[cfg(not(target_arch = "wasm32"))]
    "createReadStream",
    #[cfg(not(target_arch = "wasm32"))]
    "createWriteStream",
    #[cfg(not(target_arch = "wasm32"))]
    "watch",
    "constants",
    #[cfg(not(target_arch = "wasm32"))]
    "promises",
    "readFile",
    "writeFile",
    "appendFile",
    "stat",
    "lstat",
    "mkdir",
    "readdir",
    "access",
    "mkdtemp",
    "rm",
    "rmdir",
    "unlink",
    "rename",
    "copyFile",
    "realpath",
    "utimes",
    "chownSync",
    "lchownSync",
    "fchownSync",
    "lchmodSync",
    "lutimesSync",
    "futimesSync",
    "fdatasyncSync",
    "fchmodSync",
    "linkSync",
    "statfsSync",
    "opendirSync",
    "Dir",
    "globSync",
    "openAsBlobSync",
    "mkstempSync",
    "mkdtempDisposableSync",
    "watchFile",
    "unwatchFile",
    "StatWatcher",
    "Stats",
    "StatFs",
    "readvSync",
    "writevSync",
    "chown",
    "lchown",
    "fchown",
    "lchmod",
    "lutimes",
    "futimes",
    "fdatasync",
    "fchmod",
    "link",
    "statfs",
    "opendir",
    "glob",
    "openAsBlob",
    "mkstemp",
    "readv",
    "writev",
    "exists",
    #[cfg(not(target_arch = "wasm32"))]
    "ReadStream",
    #[cfg(not(target_arch = "wasm32"))]
    "WriteStream",
    #[cfg(not(target_arch = "wasm32"))]
    "FileReadStream",
    #[cfg(not(target_arch = "wasm32"))]
    "FileWriteStream",
    #[cfg(not(target_arch = "wasm32"))]
    "FSWatcher",
];

#[cfg(not(target_arch = "wasm32"))]
const FS_PROMISES_EXPORTS: &[&str] = &[
    "readFile",
    "writeFile",
    "appendFile",
    "stat",
    "lstat",
    "readdir",
    "mkdir",
    "rm",
    "rmdir",
    "unlink",
    "rename",
    "copyFile",
    "realpath",
    "mkdtemp",
    "open",
    "access",
    "symlink",
    "readlink",
    "chmod",
    "cp",
    "truncate",
    "watch",
    "constants",
    "utimes",
    "chown",
    "lchown",
    "lchmod",
    "lutimes",
    "link",
    "statfs",
    "opendir",
    "glob",
    "mkdtempDisposable",
    "mkstemp",
];

const CHILD_PROCESS_EXPORTS: &[&str] = &[
    "spawnSync",
    "execFileSync",
    "execSync",
    #[cfg(not(target_arch = "wasm32"))]
    "exec",
    #[cfg(not(target_arch = "wasm32"))]
    "execFile",
    #[cfg(not(target_arch = "wasm32"))]
    "spawn",
    #[cfg(not(target_arch = "wasm32"))]
    "ChildProcess",
    #[cfg(not(target_arch = "wasm32"))]
    "fork",
];
const BUFFER_EXPORTS: &[&str] = &[
    "Buffer",
    "SlowBuffer",
    "Blob",
    "File",
    "atob",
    "btoa",
    "isUtf8",
    "isAscii",
    "isLatin1",
    "constants",
    "kMaxLength",
    "kStringMaxLength",
    "INSPECT_MAX_BYTES",
    "transcode",
    "resolveObjectURL",
];
const URL_EXPORTS: &[&str] = &[
    "fileURLToPath",
    "pathToFileURL",
    "URL",
    "URLSearchParams",
    "URLPattern",
    "parse",
    "format",
    "resolve",
    "Url",
    "domainToASCII",
    "domainToUnicode",
    "urlToHttpOptions",
    "resolveObject",
    "fileURLToPathBuffer",
];
const CRYPTO_EXPORTS: &[&str] = &[
    "randomBytes",
    "randomUUID",
    "createHash",
    "createHmac",
    "pbkdf2Sync",
    "timingSafeEqual",
    "createCipheriv",
    "createDecipheriv",
    "scryptSync",
    #[cfg(not(target_arch = "wasm32"))]
    "scrypt",
    "hkdfSync",
    #[cfg(not(target_arch = "wasm32"))]
    "hkdf",
    #[cfg(not(target_arch = "wasm32"))]
    "pbkdf2",
    "hash",
    "randomInt",
    "randomFillSync",
    #[cfg(not(target_arch = "wasm32"))]
    "randomFill",
    "getHashes",
    "webcrypto",
    "constants",
    "KeyObject",
    "createSecretKey",
    "createPrivateKey",
    "createPublicKey",
    "createSign",
    "createVerify",
    "generateKeyPairSync",
    "generateKeyPair",
    "diffieHellman",
    "sign",
    "verify",
    "publicEncrypt",
    "privateDecrypt",
    "subtle",
    "getRandomValues",
    "randomUUIDv7",
    "Hash",
    "Hmac",
    "Sign",
    "Verify",
    "Cipheriv",
    "Decipheriv",
    "X509Certificate",
    "Certificate",
    "ECDH",
    "createECDH",
    "DiffieHellman",
    "createDiffieHellman",
    "DiffieHellmanGroup",
    "createDiffieHellmanGroup",
    "getDiffieHellman",
    "checkPrime",
    "checkPrimeSync",
    "generatePrime",
    "generatePrimeSync",
    "generateKey",
    "generateKeySync",
    "getCiphers",
    "getCurves",
    "getCipherInfo",
    "getFips",
    "setFips",
    "secureHeapUsed",
    "privateEncrypt",
    "publicDecrypt",
    "argon2",
    "argon2Sync",
    "encapsulate",
    "decapsulate",
];
const EVENTS_EXPORTS: &[&str] = &[
    "defaultMaxListeners",
    "errorMonitor",
    "captureRejectionSymbol",
    "captureRejections",
    "EventEmitter",
    "once",
    "on",
    "getEventListeners",
    "setMaxListeners",
    "addAbortListener",
    "listenerCount",
    "getMaxListeners",
    "EventEmitterAsyncResource",
];
const UTIL_EXPORTS: &[&str] = &[
    "format",
    "formatWithOptions",
    "inspect",
    "promisify",
    "callbackify",
    "deprecate",
    "inherits",
    "parseArgs",
    "parseEnv",
    "styleText",
    "stripVTControlCharacters",
    "TextEncoder",
    "TextDecoder",
    "isDeepStrictEqual",
    "aborted",
    "debuglog",
    "debug",
    "types",
    "_errnoException",
    "_exceptionWithHostPort",
    "_extend",
    "MIMEParams",
    "MIMEType",
    "convertProcessSignalToExitCode",
    "debounce",
    "diff",
    "getCallSites",
    "getSystemErrorMap",
    "getSystemErrorMessage",
    "getSystemErrorName",
    "isArray",
    "isPartialDeepStrictEqual",
    "markPromiseAsHandled",
    "setTraceSigInt",
    "throttle",
    "toUSVString",
    "transferableAbortController",
    "transferableAbortSignal",
];
const UTIL_TYPES_EXPORTS: &[&str] = &[
    "isAnyArrayBuffer",
    "isArgumentsObject",
    "isArrayBuffer",
    "isArrayBufferView",
    "isAsyncFunction",
    "isBigInt64Array",
    "isBigIntObject",
    "isBigUint64Array",
    "isBooleanObject",
    "isBoxedPrimitive",
    "isCryptoKey",
    "isDataView",
    "isDate",
    "isExternal",
    "isFloat16Array",
    "isFloat32Array",
    "isFloat64Array",
    "isGeneratorFunction",
    "isGeneratorObject",
    "isInt8Array",
    "isInt16Array",
    "isInt32Array",
    "isKeyObject",
    "isMap",
    "isMapIterator",
    "isModuleNamespaceObject",
    "isNativeError",
    "isNumberObject",
    "isPromise",
    "isProxy",
    "isRegExp",
    "isSet",
    "isSetIterator",
    "isSharedArrayBuffer",
    "isStringObject",
    "isSymbolObject",
    "isTypedArray",
    "isUint8Array",
    "isUint8ClampedArray",
    "isUint16Array",
    "isUint32Array",
    "isWeakMap",
    "isWeakSet",
];
const ASSERT_EXPORTS: &[&str] = &[
    "AssertionError",
    "ok",
    "equal",
    "notEqual",
    "strictEqual",
    "notStrictEqual",
    "deepEqual",
    "notDeepEqual",
    "deepStrictEqual",
    "notDeepStrictEqual",
    "throws",
    "doesNotThrow",
    "rejects",
    "doesNotReject",
    "match",
    "doesNotMatch",
    "ifError",
    "fail",
    "strict",
    "partialDeepStrictEqual",
    "Assert",
];
const STREAM_EXPORTS: &[&str] = &[
    "Stream",
    "Readable",
    "Writable",
    "Duplex",
    "Transform",
    "PassThrough",
    "pipeline",
    "finished",
    "compose",
    "addAbortSignal",
    "isErrored",
    "isReadable",
    "isWritable",
    "getDefaultHighWaterMark",
    "setDefaultHighWaterMark",
    "promises",
    "consumers",
];
const STREAM_PROMISES_EXPORTS: &[&str] = &["pipeline", "finished"];
const STREAM_WEB_EXPORTS: &[&str] = &[
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "ReadableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "WritableStream",
    "TransformStreamDefaultController",
    "TransformStream",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "ReadableByteStreamController",
    "ReadableStreamBYOBReader",
    "ReadableStreamBYOBRequest",
    "TextEncoderStream",
    "TextDecoderStream",
    "CompressionStream",
    "DecompressionStream",
];
const STREAM_CONSUMERS_EXPORTS: &[&str] =
    &["arrayBuffer", "blob", "buffer", "bytes", "json", "text"];
const STRING_DECODER_EXPORTS: &[&str] = &["StringDecoder"];
const QUERYSTRING_EXPORTS: &[&str] = &[
    "parse",
    "stringify",
    "escape",
    "unescape",
    "unescapeBuffer",
    "decode",
    "encode",
];
const ZLIB_EXPORTS: &[&str] = &[
    "gzipSync",
    "gunzipSync",
    "deflateSync",
    "inflateSync",
    "deflateRawSync",
    "inflateRawSync",
    "unzipSync",
    "crc32",
    #[cfg(not(target_arch = "wasm32"))]
    "gzip",
    #[cfg(not(target_arch = "wasm32"))]
    "gunzip",
    #[cfg(not(target_arch = "wasm32"))]
    "deflate",
    #[cfg(not(target_arch = "wasm32"))]
    "inflate",
    #[cfg(not(target_arch = "wasm32"))]
    "deflateRaw",
    #[cfg(not(target_arch = "wasm32"))]
    "inflateRaw",
    #[cfg(not(target_arch = "wasm32"))]
    "unzip",
    #[cfg(not(target_arch = "wasm32"))]
    "createGzip",
    #[cfg(not(target_arch = "wasm32"))]
    "createGunzip",
    #[cfg(not(target_arch = "wasm32"))]
    "createDeflate",
    #[cfg(not(target_arch = "wasm32"))]
    "createInflate",
    #[cfg(not(target_arch = "wasm32"))]
    "createDeflateRaw",
    #[cfg(not(target_arch = "wasm32"))]
    "createInflateRaw",
    #[cfg(not(target_arch = "wasm32"))]
    "createUnzip",
    "brotliCompressSync",
    "brotliDecompressSync",
    #[cfg(not(target_arch = "wasm32"))]
    "brotliCompress",
    #[cfg(not(target_arch = "wasm32"))]
    "brotliDecompress",
    #[cfg(not(target_arch = "wasm32"))]
    "createBrotliCompress",
    #[cfg(not(target_arch = "wasm32"))]
    "createBrotliDecompress",
    "Deflate",
    "Inflate",
    "Gzip",
    "Gunzip",
    "DeflateRaw",
    "InflateRaw",
    "Unzip",
    "BrotliCompress",
    "BrotliDecompress",
    "ZstdCompress",
    "ZstdDecompress",
    "zstdCompressSync",
    "zstdDecompressSync",
    #[cfg(not(target_arch = "wasm32"))]
    "zstdCompress",
    #[cfg(not(target_arch = "wasm32"))]
    "zstdDecompress",
    #[cfg(not(target_arch = "wasm32"))]
    "createZstdCompress",
    #[cfg(not(target_arch = "wasm32"))]
    "createZstdDecompress",
    "Z_MIN_CHUNK",
    "constants",
    "codes",
];
const CONSTANTS_EXPORTS: &[&str] = &[
    "RTLD_LAZY",
    "RTLD_NOW",
    "RTLD_GLOBAL",
    "RTLD_LOCAL",
    "RTLD_DEEPBIND",
    "E2BIG",
    "EACCES",
    "EADDRINUSE",
    "EADDRNOTAVAIL",
    "EAFNOSUPPORT",
    "EAGAIN",
    "EALREADY",
    "EBADF",
    "EBADMSG",
    "EBUSY",
    "ECANCELED",
    "ECHILD",
    "ECONNABORTED",
    "ECONNREFUSED",
    "ECONNRESET",
    "EDEADLK",
    "EDESTADDRREQ",
    "EDOM",
    "EDQUOT",
    "EEXIST",
    "EFAULT",
    "EFBIG",
    "EHOSTUNREACH",
    "EIDRM",
    "EILSEQ",
    "EINPROGRESS",
    "EINTR",
    "EINVAL",
    "EIO",
    "EISCONN",
    "EISDIR",
    "ELOOP",
    "EMFILE",
    "EMLINK",
    "EMSGSIZE",
    "EMULTIHOP",
    "ENAMETOOLONG",
    "ENETDOWN",
    "ENETRESET",
    "ENETUNREACH",
    "ENFILE",
    "ENOBUFS",
    "ENODATA",
    "ENODEV",
    "ENOENT",
    "ENOEXEC",
    "ENOLCK",
    "ENOLINK",
    "ENOMEM",
    "ENOMSG",
    "ENOPROTOOPT",
    "ENOSPC",
    "ENOSR",
    "ENOSTR",
    "ENOSYS",
    "ENOTCONN",
    "ENOTDIR",
    "ENOTEMPTY",
    "ENOTSOCK",
    "ENOTSUP",
    "ENOTTY",
    "ENXIO",
    "EOPNOTSUPP",
    "EOVERFLOW",
    "EPERM",
    "EPIPE",
    "EPROTO",
    "EPROTONOSUPPORT",
    "EPROTOTYPE",
    "ERANGE",
    "EROFS",
    "ESPIPE",
    "ESRCH",
    "ESTALE",
    "ETIME",
    "ETIMEDOUT",
    "ETXTBSY",
    "EWOULDBLOCK",
    "EXDEV",
    "PRIORITY_LOW",
    "PRIORITY_BELOW_NORMAL",
    "PRIORITY_NORMAL",
    "PRIORITY_ABOVE_NORMAL",
    "PRIORITY_HIGH",
    "PRIORITY_HIGHEST",
    "SIGHUP",
    "SIGINT",
    "SIGQUIT",
    "SIGILL",
    "SIGTRAP",
    "SIGABRT",
    "SIGIOT",
    "SIGBUS",
    "SIGFPE",
    "SIGKILL",
    "SIGUSR1",
    "SIGSEGV",
    "SIGUSR2",
    "SIGPIPE",
    "SIGALRM",
    "SIGTERM",
    "SIGCHLD",
    "SIGSTKFLT",
    "SIGCONT",
    "SIGSTOP",
    "SIGTSTP",
    "SIGTTIN",
    "SIGTTOU",
    "SIGURG",
    "SIGXCPU",
    "SIGXFSZ",
    "SIGVTALRM",
    "SIGPROF",
    "SIGWINCH",
    "SIGIO",
    "SIGPOLL",
    "SIGPWR",
    "SIGSYS",
    "UV_FS_SYMLINK_DIR",
    "UV_FS_SYMLINK_JUNCTION",
    "O_RDONLY",
    "O_WRONLY",
    "O_RDWR",
    "UV_DIRENT_UNKNOWN",
    "UV_DIRENT_FILE",
    "UV_DIRENT_DIR",
    "UV_DIRENT_LINK",
    "UV_DIRENT_FIFO",
    "UV_DIRENT_SOCKET",
    "UV_DIRENT_CHAR",
    "UV_DIRENT_BLOCK",
    "S_IFMT",
    "S_IFREG",
    "S_IFDIR",
    "S_IFCHR",
    "S_IFBLK",
    "S_IFIFO",
    "S_IFLNK",
    "S_IFSOCK",
    "O_CREAT",
    "O_EXCL",
    "UV_FS_O_FILEMAP",
    "UV_FS_O_TEMPORARY",
    "UV_FS_O_SHORT_LIVED",
    "UV_FS_O_SEQUENTIAL",
    "UV_FS_O_RANDOM",
    "O_NOCTTY",
    "O_TRUNC",
    "O_APPEND",
    "O_DIRECTORY",
    "O_NOATIME",
    "O_NOFOLLOW",
    "O_SYNC",
    "O_DSYNC",
    "O_DIRECT",
    "O_NONBLOCK",
    "S_IRWXU",
    "S_IRUSR",
    "S_IWUSR",
    "S_IXUSR",
    "S_IRWXG",
    "S_IRGRP",
    "S_IWGRP",
    "S_IXGRP",
    "S_IRWXO",
    "S_IROTH",
    "S_IWOTH",
    "S_IXOTH",
    "F_OK",
    "R_OK",
    "W_OK",
    "X_OK",
    "UV_FS_COPYFILE_EXCL",
    "COPYFILE_EXCL",
    "UV_FS_COPYFILE_FICLONE",
    "COPYFILE_FICLONE",
    "UV_FS_COPYFILE_FICLONE_FORCE",
    "COPYFILE_FICLONE_FORCE",
    "OPENSSL_VERSION_NUMBER",
    "SSL_OP_ALL",
    "SSL_OP_ALLOW_NO_DHE_KEX",
    "SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION",
    "SSL_OP_CIPHER_SERVER_PREFERENCE",
    "SSL_OP_CISCO_ANYCONNECT",
    "SSL_OP_COOKIE_EXCHANGE",
    "SSL_OP_CRYPTOPRO_TLSEXT_BUG",
    "SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS",
    "SSL_OP_LEGACY_SERVER_CONNECT",
    "SSL_OP_NO_COMPRESSION",
    "SSL_OP_NO_ENCRYPT_THEN_MAC",
    "SSL_OP_NO_QUERY_MTU",
    "SSL_OP_NO_RENEGOTIATION",
    "SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION",
    "SSL_OP_NO_SSLv2",
    "SSL_OP_NO_SSLv3",
    "SSL_OP_NO_TICKET",
    "SSL_OP_NO_TLSv1",
    "SSL_OP_NO_TLSv1_1",
    "SSL_OP_NO_TLSv1_2",
    "SSL_OP_NO_TLSv1_3",
    "SSL_OP_PRIORITIZE_CHACHA",
    "SSL_OP_TLS_ROLLBACK_BUG",
    "ENGINE_METHOD_RSA",
    "ENGINE_METHOD_DSA",
    "ENGINE_METHOD_DH",
    "ENGINE_METHOD_RAND",
    "ENGINE_METHOD_EC",
    "ENGINE_METHOD_CIPHERS",
    "ENGINE_METHOD_DIGESTS",
    "ENGINE_METHOD_PKEY_METHS",
    "ENGINE_METHOD_PKEY_ASN1_METHS",
    "ENGINE_METHOD_ALL",
    "ENGINE_METHOD_NONE",
    "DH_CHECK_P_NOT_SAFE_PRIME",
    "DH_CHECK_P_NOT_PRIME",
    "DH_UNABLE_TO_CHECK_GENERATOR",
    "DH_NOT_SUITABLE_GENERATOR",
    "RSA_PKCS1_PADDING",
    "RSA_SSLV23_PADDING",
    "RSA_NO_PADDING",
    "RSA_PKCS1_OAEP_PADDING",
    "RSA_X931_PADDING",
    "RSA_PKCS1_PSS_PADDING",
    "RSA_PSS_SALTLEN_DIGEST",
    "RSA_PSS_SALTLEN_MAX_SIGN",
    "RSA_PSS_SALTLEN_AUTO",
    "defaultCoreCipherList",
    "TLS1_VERSION",
    "TLS1_1_VERSION",
    "TLS1_2_VERSION",
    "TLS1_3_VERSION",
    "POINT_CONVERSION_COMPRESSED",
    "POINT_CONVERSION_UNCOMPRESSED",
    "POINT_CONVERSION_HYBRID",
    "defaultCipherList",
];
const V8_NODE_EXPORTS: &[&str] = &[
    "startupSnapshot",
    "Serializer",
    "Deserializer",
    "DefaultSerializer",
    "DefaultDeserializer",
    "cachedDataVersionTag",
    "getHeapStatistics",
    "getHeapSpaceStatistics",
    "getHeapCodeStatistics",
    "getHeapSnapshot",
    "getCppHeapStatistics",
    "GCProfiler",
    "promiseHooks",
    "writeHeapSnapshot",
    "queryObjects",
    "setHeapSnapshotNearHeapLimit",
    "setHeapProfileNearHeapLimit",
    "startCpuProfile",
    "startHeapProfile",
    "isStringOneByteRepresentation",
    "setFlagsFromString",
    "takeCoverage",
    "stopCoverage",
    "serialize",
    "deserialize",
];
#[cfg(not(target_arch = "wasm32"))]
const VM_EXPORTS: &[&str] = &[
    "Script",
    "createScript",
    "createContext",
    "isContext",
    "runInContext",
    "runInNewContext",
    "runInThisContext",
    "compileFunction",
    "measureMemory",
    "constants",
];
const PUNYCODE_EXPORTS: &[&str] = &[
    "version",
    "ucs2",
    "encode",
    "decode",
    "toASCII",
    "toUnicode",
];
const TEST_EXPORTS: &[&str] = &[
    "test",
    "it",
    "describe",
    "suite",
    "before",
    "after",
    "beforeEach",
    "afterEach",
    "mock",
    "run",
    "snapshot",
    "getTestContext",
    "skip",
    "todo",
    "only",
    "expectFailure",
    "assert",
];
const TEST_REPORTERS_EXPORTS: &[&str] = &["tap", "spec", "dot", "junit", "lcov"];
const WORKER_THREADS_EXPORTS: &[&str] = &[
    "BroadcastChannel",
    "MessageChannel",
    "MessagePort",
    "SHARE_ENV",
    "Worker",
    "getEnvironmentData",
    "isInternalThread",
    "isMainThread",
    "isMarkedAsUntransferable",
    "locks",
    "markAsUncloneable",
    "markAsUntransferable",
    "moveMessagePortToContext",
    "parentPort",
    "postMessageToThread",
    "receiveMessageOnPort",
    "resourceLimits",
    "setEnvironmentData",
    "threadId",
    "threadName",
    "workerData",
];
#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
const TIMERS_EXPORTS: &[&str] = &[
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "setImmediate",
    "clearImmediate",
    "promises",
];
#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
const TIMERS_PROMISES_EXPORTS: &[&str] =
    &["setTimeout", "setInterval", "setImmediate", "scheduler"];
const DIAGNOSTICS_CHANNEL_EXPORTS: &[&str] = &[
    "Channel",
    "TracingChannel",
    "channel",
    "hasSubscribers",
    "subscribe",
    "unsubscribe",
    "tracingChannel",
    "boundedChannel",
    "BoundedChannel",
];
const PERF_HOOKS_EXPORTS: &[&str] = &[
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PerformanceObserverEntryList",
    "PerformanceResourceTiming",
    "constants",
    "createHistogram",
    "createSlidingWindowHistogram",
    "eventLoopUtilization",
    "importHistogram",
    "monitorEventLoopDelay",
    "performance",
    "timerify",
];
const ASYNC_HOOKS_EXPORTS: &[&str] = &[
    "AsyncLocalStorage",
    "AsyncResource",
    "executionAsyncId",
    "triggerAsyncId",
    "executionAsyncResource",
    "asyncWrapProviders",
    "createHook",
];
const READLINE_EXPORTS: &[&str] = &[
    "Interface",
    "clearLine",
    "clearScreenDown",
    "createInterface",
    "cursorTo",
    "emitKeypressEvents",
    "moveCursor",
    "promises",
];
const READLINE_PROMISES_EXPORTS: &[&str] = &["Interface", "Readline", "createInterface"];
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
const QUIC_EXPORTS: &[&str] = &[
    "connect",
    "listen",
    "listEndpoints",
    "QuicEndpoint",
    "QuicSession",
    "QuicStream",
    "QuicError",
    "constants",
];
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
const FFI_EXPORTS: &[&str] = &[
    "DynamicLibrary",
    "dlopen",
    "dlclose",
    "dlsym",
    "exportArrayBuffer",
    "exportArrayBufferView",
    "exportString",
    "exportBuffer",
    "getInt8",
    "getUint8",
    "getInt16",
    "getUint16",
    "getInt32",
    "getUint32",
    "getInt64",
    "getUint64",
    "getFloat32",
    "getFloat64",
    "getCurrentEventLoop",
    "getRawPointer",
    "setInt8",
    "setUint8",
    "setInt16",
    "setUint16",
    "setInt32",
    "setUint32",
    "setInt64",
    "setUint64",
    "setFloat32",
    "setFloat64",
    "suffix",
    "toString",
    "toArrayBuffer",
    "toBuffer",
    "types",
];

const SEA_EXPORTS: &[&str] = &[
    "isSea",
    "getAsset",
    "getAssetAsBlob",
    "getRawAsset",
    "getAssetKeys",
];
#[cfg(not(target_arch = "wasm32"))]
const REPL_EXPORTS: &[&str] = &[
    "start",
    "writer",
    "REPLServer",
    "REPL_MODE_SLOPPY",
    "REPL_MODE_STRICT",
    "Recoverable",
    "isValidSyntax",
];
#[cfg(not(target_arch = "wasm32"))]
const NET_EXPORTS: &[&str] = &[
    "SocketAddress",
    "BlockList",
    "Socket",
    "Server",
    "createServer",
    "createConnection",
    "connect",
    "isIP",
    "isIPv4",
    "isIPv6",
    "getDefaultAutoSelectFamily",
    "setDefaultAutoSelectFamily",
    "getDefaultAutoSelectFamilyAttemptTimeout",
    "setDefaultAutoSelectFamilyAttemptTimeout",
];

#[cfg(not(target_arch = "wasm32"))]
const TLS_EXPORTS: &[&str] = &[
    "TLSSocket",
    "Server",
    "DEFAULT_CIPHERS",
    "DEFAULT_ECDH_CURVE",
    "DEFAULT_MAX_VERSION",
    "DEFAULT_MIN_VERSION",
    "rootCertificates",
    "checkServerIdentity",
    "connect",
    "createSecureContext",
    "createServer",
    "getCiphers",
];

#[cfg(not(target_arch = "wasm32"))]
const DNS_EXPORTS: &[&str] = &[
    "Resolver",
    "ADDRCONFIG",
    "ALL",
    "V4MAPPED",
    "BADFAMILY",
    "BADFLAGS",
    "BADHINTS",
    "BADNAME",
    "BADQUERY",
    "BADRESP",
    "BADSTR",
    "CANCELLED",
    "CONNREFUSED",
    "DESTRUCTION",
    "EOF",
    "FILE",
    "FORMERR",
    "LOADIPHLPAPI",
    "NODATA",
    "NOMEM",
    "NONAME",
    "NOTFOUND",
    "NOTIMP",
    "NOTINITIALIZED",
    "REFUSED",
    "SERVFAIL",
    "TIMEOUT",
    "ADDRGETNETWORKPARAMS",
    "getDefaultResultOrder",
    "setDefaultResultOrder",
    "getServers",
    "setServers",
    "lookup",
    "lookupService",
    "resolve",
    "resolve4",
    "resolve6",
    "resolveAny",
    "resolveCaa",
    "resolveCname",
    "resolveMx",
    "resolveNaptr",
    "resolveNs",
    "resolvePtr",
    "resolveSoa",
    "resolveSrv",
    "resolveTlsa",
    "resolveTxt",
    "reverse",
    "promises",
];

/// NDNS-18: promises surface without hint constants or self-reference.
#[cfg(not(target_arch = "wasm32"))]
const DNS_PROMISES_EXPORTS: &[&str] = &[
    "Resolver",
    "BADFAMILY",
    "BADFLAGS",
    "BADHINTS",
    "BADNAME",
    "BADQUERY",
    "BADRESP",
    "BADSTR",
    "CANCELLED",
    "CONNREFUSED",
    "DESTRUCTION",
    "EOF",
    "FILE",
    "FORMERR",
    "LOADIPHLPAPI",
    "NODATA",
    "NOMEM",
    "NONAME",
    "NOTFOUND",
    "NOTIMP",
    "NOTINITIALIZED",
    "REFUSED",
    "SERVFAIL",
    "TIMEOUT",
    "ADDRGETNETWORKPARAMS",
    "getDefaultResultOrder",
    "setDefaultResultOrder",
    "getServers",
    "setServers",
    "lookup",
    "lookupService",
    "resolve",
    "resolve4",
    "resolve6",
    "resolveAny",
    "resolveCaa",
    "resolveCname",
    "resolveMx",
    "resolveNaptr",
    "resolveNs",
    "resolvePtr",
    "resolveSoa",
    "resolveSrv",
    "resolveTlsa",
    "resolveTxt",
    "reverse",
];

#[cfg(not(target_arch = "wasm32"))]
const HTTP_EXPORTS: &[&str] = &[
    "Agent",
    "IncomingMessage",
    "OutgoingMessage",
    "ServerResponse",
    "ClientRequest",
    "Server",
    "METHODS",
    "STATUS_CODES",
    "globalAgent",
    "maxHeaderSize",
    "createServer",
    "request",
    "get",
    "validateHeaderName",
    "validateHeaderValue",
];

#[cfg(not(target_arch = "wasm32"))]
const HTTPS_EXPORTS: &[&str] = &[
    "Agent",
    "Server",
    "globalAgent",
    "createServer",
    "request",
    "get",
];

#[cfg(not(target_arch = "wasm32"))]
const HTTP2_EXPORTS: &[&str] = &[
    "connect",
    "constants",
    "createServer",
    "createSecureServer",
    "getDefaultSettings",
    "getPackedSettings",
    "getUnpackedSettings",
    "performServerHandshake",
    "sensitiveHeaders",
    "Http2Session",
    "ClientHttp2Session",
    "ServerHttp2Session",
    "Http2Stream",
    "ClientHttp2Stream",
    "ServerHttp2Stream",
    "Http2Server",
    "Http2SecureServer",
    "Http2ServerRequest",
    "Http2ServerResponse",
];

const TTY_EXPORTS: &[&str] = &["ReadStream", "WriteStream", "isatty"];
const MODULE_EXPORTS: &[&str] = &[
    "Module",
    "SourceMap",
    "_cache",
    "_extensions",
    "_findPath",
    "_initPaths",
    "_load",
    "_nodeModulePaths",
    "_pathCache",
    "_preloadModules",
    "_resolveFilename",
    "_resolveLookupPaths",
    "builtinModules",
    "constants",
    "createRequire",
    "enableCompileCache",
    "findPackageJSON",
    "findSourceMap",
    "flushCompileCache",
    "getCompileCacheDir",
    "getSourceMapsSupport",
    "globalPaths",
    "isBuiltin",
    "register",
    "registerHooks",
    "runMain",
    "setSourceMapsSupport",
    "stripTypeScriptTypes",
    "syncBuiltinESMExports",
    "wrap",
    "wrapper",
];
const CONSOLE_EXPORTS: &[&str] = &[
    "Console",
    "assert",
    "clear",
    "context",
    "count",
    "countReset",
    "createTask",
    "debug",
    "dir",
    "dirxml",
    "error",
    "group",
    "groupCollapsed",
    "groupEnd",
    "info",
    "log",
    "profile",
    "profileEnd",
    "table",
    "time",
    "timeEnd",
    "timeLog",
    "timeStamp",
    "trace",
    "warn",
];

/// Context-local native state holding the cached `node:*` module objects,
/// bounded open file descriptor table, open incremental digest table, and open
/// symmetric cipher table.
/// Lifecycle dispatchers captured by `processRegisterLifecycle` before
/// [`NodeCompatState`] itself is stored as context userdata; moved into
/// the state at construction time.
pub(super) struct PendingProcessLifecycle {
    // (fields below)
    pub(super) uncaught: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) unhandled: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) finish: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) finish_fatal: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) signal: RefCell<Option<Persistent<Function<'static>>>>,
}

/// One evaluated builtin module retained for `syncBuiltinESMExports`
/// (NMOD-05): its declared module exports can be re-set from the module
/// object after CJS patching. The raw `JSModuleDef` address is retained
/// (H3): the def is owned by the runtime context for its lifetime and
/// this entry is cleared on teardown with the rest of
/// [`NodeCompatState`]. No `Module`/`Exports` layout is assumed.
pub(super) struct BuiltinSyncEntry {
    /// Address of the context-owned `qjs::JSModuleDef`.
    def: usize,
    names: Vec<String>,
    obj: Persistent<Object<'static>>,
}

pub(super) struct NodeCompatState {
    pub(super) path: Persistent<Object<'static>>,
    pub(super) path_posix: Persistent<Object<'static>>,
    pub(super) path_win32: Persistent<Object<'static>>,
    pub(super) os: Persistent<Object<'static>>,
    pub(super) process: Persistent<Object<'static>>,
    pub(super) fs: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fs_promises: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) child_process: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) buffer: Persistent<Object<'static>>,
    pub(super) url: Persistent<Object<'static>>,
    pub(super) crypto: Persistent<Object<'static>>,
    pub(super) events: Persistent<Object<'static>>,
    pub(super) util: Persistent<Object<'static>>,
    pub(super) util_types: Persistent<Object<'static>>,
    pub(super) assert: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) assert_strict: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(super) timers: Persistent<Object<'static>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(super) timers_promises: Persistent<Object<'static>>,
    pub(super) stream: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) stream_promises: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) stream_web: Persistent<Object<'static>>,
    pub(super) stream_consumers: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) string_decoder: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) querystring: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) zlib: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) diagnostics_channel: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) perf_hooks: Persistent<Object<'static>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) net: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) tls: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) dns: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) dns_promises: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) http: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) https: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) http2: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) tty: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    dgram: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) module: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) console: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) readline: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) readline_promises: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) sea: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
    pub(super) quic: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    pub(super) ffi: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    pub(super) ffi_runtime: Option<Rc<vaeljs_ffi::FfiRuntime>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) repl: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) async_hooks: Persistent<Object<'static>>,
    pub(super) constants: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) v8: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) vm: RefCell<Option<Persistent<Object<'static>>>>,
    punycode: RefCell<Option<Persistent<Object<'static>>>>,
    node_test: RefCell<Option<Persistent<Object<'static>>>>,
    test_reporters: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) worker_threads: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
    pub(super) sqlite: RefCell<Option<Persistent<Object<'static>>>>,
    pub(super) web_globals: Persistent<Value<'static>>,
    pub(super) get_builtin: Persistent<Function<'static>>,
    /// Worker-owned environment store shared with `vael:os/env`; `None` on the main
    /// thread, where reads go to the live process environment.
    pub(super) worker_env: Option<Rc<RefCell<crate::vael::SharedEnvStore>>>,
    /// Worker-owned `process.env` fallback snapshot when `worker_env` is seeded
    /// explicitly without `VaelState`; kept for `install_process_env`.
    pub(super) process_env: RefCell<Option<HashMap<String, String>>>,
    /// Tree-shared runtime permission engine, mirrored from `VaelState` at
    /// install time so env/fs gates work even without `VaelState`.
    pub(super) permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    /// Startup cwd anchored at runtime creation.
    pub(super) permission_cwd: std::path::PathBuf,
    /// Cached sealed-`allow_all` fast-path flag.
    pub(super) permission_fast_path: bool,
    /// True when this runtime runs inside a `node:worker_threads` worker.
    pub(super) is_worker: bool,
    /// Shared `util.setTraceSigInt` subscription state (R4): the same
    /// `Arc` the host closures capture, kept here so `Drop` can clear
    /// the OS subscription when the context goes away.
    trace_sigint: Option<Arc<LiteTraceSigIntState>>,
    /// JS lifecycle dispatchers registered by the node:process factory.
    pub(super) lifecycle_uncaught: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) lifecycle_unhandled: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) lifecycle_finish: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) lifecycle_finish_fatal: RefCell<Option<Persistent<Function<'static>>>>,
    pub(super) lifecycle_signal: RefCell<Option<Persistent<Function<'static>>>>,
    /// Embedder stdin sink shared with the node:process stdin reader.
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    pub(super) custom_stdin: Option<vaeljs_builtins::stdio::Stdin>,
    /// OS signals delivered by the vaeljs-std dispatcher thread (bounded
    /// queue of Copy tags; see `MAX_PENDING_PROCESS_SIGNALS`).
    pub(super) signal_pending: std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<vaeljs_std::os::signals::Signal>>,
    >,
    /// Raw-mode stream acquisitions held by this runtime (SEC-H3), mapping
    /// each fd to this runtime's stream count. This runtime holds exactly
    /// one global raw-mode lease per fd (acquired on the `0 -> 1`
    /// transition), regardless of how many streams share the fd, so
    /// closing one stream never restores the terminal while another in
    /// this runtime still needs raw mode.
    pub(super) raw_mode_fds: RefCell<std::collections::HashMap<i32, usize>>,
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) signal_subscriptions:
        RefCell<std::collections::HashMap<String, vaeljs_std::os::signals::Subscription>>,
    pub(super) fd_table: Arc<FdTable>,
    pub(super) digest_table: RefCell<DigestTable>,
    pub(super) cipher_table: RefCell<CipherTable>,
    pub(super) zlib_streams: RefCell<ZlibStreamTable>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) pending_read_targets:
        RefCell<HashMap<crate::reactor::OpId, Persistent<Value<'static>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) crypto_async_budget: Arc<NodeCryptoAsyncBudget>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) open_watchers: Arc<AtomicUsize>,
    /// Keeps the streaming child table alive for the context lifetime so `Drop`
    /// can kill and reap children after host closures are released.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(super) child_table: Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    /// Evaluated builtin modules retained for `syncBuiltinESMExports`.
    pub(super) builtin_syncers: RefCell<Vec<BuiltinSyncEntry>>,
}

unsafe impl<'js> JsLifetime<'js> for NodeCompatState {
    type Changed<'to> = NodeCompatState;
}

// SAFETY: fields are `Persistent` JS handles owned by this slot.
unsafe impl<'js> JsLifetime<'js> for PendingProcessLifecycle {
    type Changed<'to> = PendingProcessLifecycle;
}

/// Maximum OS signals queued for JS dispatch (extras are coalesced away).
#[allow(dead_code)] // unused in builds without the `vael-os` signal backend
const MAX_PENDING_PROCESS_SIGNALS: usize = 256;

impl Drop for NodeCompatState {
    fn drop(&mut self) {
        // Release only this runtime's raw-mode leases (SEC-H3): exactly one
        // global lease per fd with a positive stream count.
        for (fd, count) in std::mem::take(&mut *self.raw_mode_fds.borrow_mut()) {
            if count > 0 {
                vaeljs_node_core::tty::release_raw_mode_lease(fd);
            }
        }
        // Clear any live `util.setTraceSigInt` OS subscription (R4),
        // matching the V8 runtime's `OpState` drop of its trace state.
        if let Some(trace) = &self.trace_sigint {
            trace.clear_subscription();
        }
        #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
        if let Some(runtime) = self.ffi_runtime.take() {
            // Drop QuickJS `Persistent` callback roots before the context and
            // runtime are freed.
            runtime.shutdown();
        }
    }
}

/// Resolves an exact canonical `node:*` specifier supported by QuickJS
/// (lowercase `node:` prefix only).
pub(super) fn resolve_specifier(specifier: &str) -> Option<&'static str> {
    // `node:sys` resolves to itself (its own listed canonical specifier
    // and ESM module definition, NSYS-06); the JS module table still
    // maps it to the shared `utilMod` object so CJS identity matches Node.
    #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
    if matches!(specifier, "node:timers" | "node:timers/promises") {
        return None;
    }
    #[cfg(not(all(feature = "node-sqlite", not(target_arch = "wasm32"))))]
    if specifier == "node:sqlite" {
        return None;
    }
    #[cfg(target_arch = "wasm32")]
    if crate::is_node_module_wasm_excluded(specifier) {
        return None;
    }
    #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
    if specifier == "node:ffi" {
        return None;
    }
    #[cfg(not(all(feature = "node-quic", not(target_arch = "wasm32"))))]
    if specifier == "node:quic" {
        return None;
    }
    vaeljs_node_core::canonical::SUPPORTED_LITE_NODE_MODULES
        .iter()
        .copied()
        .find(|&canonical| canonical == specifier)
}

pub(super) fn throw_with_code<'js>(
    ctx: &Ctx<'js>,
    kind: Option<&str>,
    code: Option<&str>,
    message: &str,
) -> rquickjs::Error {
    match (kind, code) {
        (Some("RangeError"), Some(code_str)) => {
            let _ = Exception::throw_range(ctx, message);
            if ctx.has_exception() {
                let exc = ctx.catch();
                if let Some(obj) = exc.as_object() {
                    let _ = obj.prop(
                        "code",
                        Property::from(code_str)
                            .writable()
                            .enumerable()
                            .configurable(),
                    );
                }
                return ctx.throw(exc);
            }
            Exception::throw_range(ctx, message)
        }
        (Some("RangeError"), None) => Exception::throw_range(ctx, message),
        (Some("TypeError"), Some(code_str)) => throw_coded_type_error(ctx, code_str, message),
        (Some("TypeError"), None) => Exception::throw_type(ctx, message),
        (Some("SyntaxError"), Some(code_str)) => {
            let _ = Exception::throw_syntax(ctx, message);
            if ctx.has_exception() {
                let exc = ctx.catch();
                if let Some(obj) = exc.as_object() {
                    let _ = obj.prop(
                        "code",
                        Property::from(code_str)
                            .writable()
                            .enumerable()
                            .configurable(),
                    );
                }
                return ctx.throw(exc);
            }
            Exception::throw_syntax(ctx, message)
        }
        (Some("SyntaxError"), None) => Exception::throw_syntax(ctx, message),
        (_, Some(code_str)) => throw_coded_error(ctx, None, code_str, message),
        (_, None) => Exception::throw_message(ctx, message),
    }
}

fn throw_core_error(ctx: &Ctx<'_>, err: NodeCoreError) -> rquickjs::Error {
    let kind = match err.code() {
        NodeCoreErrorCode::InputTooLarge | NodeCoreErrorCode::OutputTooLarge => Some("RangeError"),
        NodeCoreErrorCode::InvalidEncoding
        | NodeCoreErrorCode::InvalidUrl
        | NodeCoreErrorCode::InvalidUrlScheme
        | NodeCoreErrorCode::InvalidFileUrlHost
        | NodeCoreErrorCode::InvalidFileUrlPath => Some("TypeError"),
        _ => None,
    };
    throw_with_code(ctx, kind, Some(node_error_code_str(&err)), &err.to_string())
}

fn throw_fs_error(ctx: &Ctx<'_>, err: FsError) -> rquickjs::Error {
    throw_with_code(ctx, None, Some(fs_error_code_str(&err)), &err.to_string())
}

fn style(is_win: bool) -> Style {
    if is_win { Style::Win32 } else { Style::Posix }
}

fn path_to_string(ctx: &Ctx<'_>, path: PathBuf) -> Result<String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| throw_with_code(ctx, None, Some("EINVAL"), "path is not valid UTF-8"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn network_string_length(ctx: &Ctx<'_>, text: &JsString<'_>) -> Result<usize> {
    let mut len: i64 = 0;
    // SAFETY: both arguments are live in this context; the length of a
    // rooted string primitive is intrinsic and cannot call guest code.
    let rc =
        unsafe { qjs::JS_GetLength(ctx.as_raw().as_ptr(), text.as_value().as_raw(), &mut len) };
    if rc < 0 {
        return Err(rquickjs::Error::Exception);
    }
    usize::try_from(len).map_err(|_| Exception::throw_range(ctx, "string length out of range"))
}

fn array_length(ctx: &Ctx<'_>, array: &Array<'_>) -> Result<usize> {
    let mut len: i64 = 0;
    let rc = unsafe { qjs::JS_GetLength(ctx.as_raw().as_ptr(), array.as_raw(), &mut len) };
    if rc < 0 || len < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            Exception::throw_type(ctx, "expected an array")
        });
    }
    usize::try_from(len).map_err(|_| Exception::throw_range(ctx, "array length out of range"))
}

fn read_string_vec<'js>(ctx: &Ctx<'js>, array: Array<'js>) -> Result<Vec<String>> {
    let count = array_length(ctx, &array)?;
    if count > MAX_CHILD_ARGS {
        return Err(Exception::throw_range(
            ctx,
            &format!("args length exceeds maximum ({MAX_CHILD_ARGS})"),
        ));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| Exception::throw_range(ctx, "args allocation failed"))?;
    for idx in 0..count {
        let index = u32::try_from(idx)
            .map_err(|_| Exception::throw_range(ctx, "args index out of range"))?;
        let val = own_array_element(
            ctx,
            &array,
            index,
            "args elements must be plain data properties",
        )?
        .ok_or_else(|| Exception::throw_type(ctx, "expected array of strings"))?;
        let Some(s) = val.as_string() else {
            return Err(Exception::throw_type(ctx, "expected array of strings"));
        };
        out.push(s.to_string()?);
    }
    Ok(out)
}

fn parsed_path_to_js<'js>(ctx: &Ctx<'js>, p: ParsedPath) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("root", p.root)?;
    obj.set("dir", p.dir)?;
    obj.set("base", p.base)?;
    obj.set("ext", p.ext)?;
    obj.set("name", p.name)?;
    Ok(obj)
}

fn set_opt_f64<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
    value: Option<f64>,
) -> Result<()> {
    match value {
        Some(v) => obj.set(key, v),
        None => obj.set(key, Value::new_null(ctx.clone())),
    }
}

fn stat_to_js<'js>(ctx: &Ctx<'js>, info: FileInfo) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    // This record also crosses a promise resolution boundary.
    obj.set_prototype(None)?;
    obj.set("isFile", info.is_file)?;
    obj.set("isDirectory", info.is_directory)?;
    obj.set("isSymbolicLink", info.is_symlink)?;
    obj.set("isFIFO", info.is_fifo)?;
    obj.set("isSocket", info.is_socket)?;
    obj.set("isBlockDevice", info.is_block_device)?;
    obj.set("isCharacterDevice", info.is_char_device)?;
    obj.set("size", info.size as f64)?;
    obj.set("mode", info.mode)?;
    obj.set("uid", f64::from(info.uid))?;
    obj.set("gid", f64::from(info.gid))?;
    obj.set("dev", info.dev as f64)?;
    obj.set("ino", info.ino as f64)?;
    obj.set("nlink", info.nlink as f64)?;
    obj.set("rdev", info.rdev as f64)?;
    obj.set("blksize", info.blksize as f64)?;
    obj.set("blocks", info.blocks as f64)?;
    set_opt_f64(ctx, &obj, "atimeMs", info.atime_ms)?;
    set_opt_f64(ctx, &obj, "mtimeMs", info.modified_ms.map(|ms| ms as f64))?;
    set_opt_f64(ctx, &obj, "ctimeMs", info.ctime_ms)?;
    set_opt_f64(ctx, &obj, "birthtimeMs", info.birthtime_ms)?;
    obj.set("atimeNs", info.atime_ns.map(|ns| ns.to_string()))?;
    obj.set("mtimeNs", info.mtime_ns.map(|ns| ns.to_string()))?;
    obj.set("ctimeNs", info.ctime_ns.map(|ns| ns.to_string()))?;
    obj.set("birthtimeNs", info.birthtime_ns.map(|ns| ns.to_string()))?;
    Ok(obj)
}

fn statfs_to_js<'js>(ctx: &Ctx<'js>, info: FsStatFs) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set_prototype(None)?;
    obj.set("type", info.fs_type)?;
    obj.set("bsize", info.bsize)?;
    obj.set("frsize", info.frsize)?;
    obj.set("blocks", info.blocks)?;
    obj.set("bfree", info.bfree)?;
    obj.set("bavail", info.bavail)?;
    obj.set("files", info.files)?;
    obj.set("ffree", info.ffree)?;
    Ok(obj)
}

fn dir_entries_to_js<'js>(
    ctx: &Ctx<'js>,
    entries: Vec<DirEntry>,
    parent_path: &str,
) -> Result<Array<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        item.set_prototype(None)?;
        item.set("name", entry.name)?;
        item.set("parentPath", parent_path)?;
        item.set("isFile", entry.is_file)?;
        item.set("isDirectory", entry.is_directory)?;
        item.set("isSymbolicLink", entry.is_symlink)?;
        arr.set(idx, item)?;
    }
    Ok(arr)
}

fn parse_encoding(ctx: &Ctx<'_>, name: &str) -> Result<Encoding> {
    Encoding::parse(name).ok_or_else(|| {
        throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_UNKNOWN_ENCODING"),
            "unknown encoding",
        )
    })
}

/// Pure-Rust extraction failure from a byte-slice borrow. Returned from
/// inside `with_uint8_array_bytes*` callbacks so no JS error is ever
/// constructed (and no engine call runs) while a `&[u8]` borrow is live;
/// callers convert it to a JS error only after the borrow has ended.
#[derive(Debug, Clone, Copy)]
enum CopyErr {
    AllocFailed,
}

fn try_copy_bytes(slice: &[u8]) -> std::result::Result<Vec<u8>, CopyErr> {
    let mut out = Vec::new();
    out.try_reserve_exact(slice.len())
        .map_err(|_| CopyErr::AllocFailed)?;
    out.extend_from_slice(slice);
    Ok(out)
}

fn finish_copy<'js>(
    ctx: &Ctx<'js>,
    copied: std::result::Result<Vec<u8>, CopyErr>,
) -> Result<Vec<u8>> {
    match copied {
        Ok(bytes) => Ok(bytes),
        Err(CopyErr::AllocFailed) => Err(Exception::throw_range(ctx, "buffer allocation failed")),
    }
}

fn read_bytes<'js>(ctx: &Ctx<'js>, value: &Value<'js>, msg: &str) -> Result<Vec<u8>> {
    let copied =
        with_uint8_array_bytes_non_shared(ctx, value, msg, |slice| Ok(try_copy_bytes(slice)))?;
    finish_copy(ctx, copied)
}

fn parse_safe_i64(ctx: &Ctx<'_>, value: f64, name: &str) -> Result<i64> {
    if !value.is_finite()
        || value.fract() != 0.0
        || !(-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&value)
    {
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("{name} must be a safe integer"),
        ));
    }
    Ok(value as i64)
}

fn parse_non_neg_u64(ctx: &Ctx<'_>, value: f64, name: &str) -> Result<u64> {
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value > MAX_SAFE_INTEGER_F64 {
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &format!("{name} must be a non-negative safe integer"),
        ));
    }
    Ok(value as u64)
}

fn parse_opt_non_neg_u64<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    name: &str,
) -> Result<Option<u64>> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let Some(num) = value.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    };
    parse_non_neg_u64(ctx, num, name).map(Some)
}

fn validate_read_position(ctx: &Ctx<'_>, position: Option<u64>, len: usize) -> Result<()> {
    if position.is_some_and(|pos| {
        pos.checked_add(len as u64)
            .is_none_or(|end| end > i64::MAX as u64)
    }) {
        return Err(throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "position is out of range",
        ));
    }
    Ok(())
}

fn parse_fd_arg(ctx: &Ctx<'_>, fd: f64) -> Result<u32> {
    let raw = parse_non_neg_u64(ctx, fd, "fd")?;
    u32::try_from(raw)
        .map_err(|_| throw_with_code(ctx, None, Some("EINVAL"), "bad file descriptor"))
}

// ---------------------------------------------------------------------------
// Host functions
// ---------------------------------------------------------------------------

fn host_path_info<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let native = Style::native();
    let obj = Object::new(ctx)?;
    obj.set("sep", sep(native))?;
    obj.set("delimiter", delimiter(native))?;
    obj.set("isWindows", native == Style::Win32)?;
    Ok(obj)
}

/// Bounded single path string read via `js_string_to_bounded_utf8`:
/// the UTF-16 length is checked against [`MAX_SINGLE_PATH_BYTES`]
/// before any Rust `String` allocation copies the value.
fn lite_bounded_path_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    field_name: &str,
) -> Result<String> {
    match crate::native::js_string_to_bounded_utf8(ctx, value, MAX_SINGLE_PATH_BYTES) {
        Ok(s) => Ok(s),
        Err(crate::native::BoundedStringError::NotString) => Err(Exception::throw_type(
            ctx,
            &format!("{field_name} must be a string"),
        )),
        Err(crate::native::BoundedStringError::TooLarge) => Err(throw_core_error(
            ctx,
            NodeCoreError::InputTooLarge {
                limit: MAX_SINGLE_PATH_BYTES,
                actual: None,
            },
        )),
        Err(crate::native::BoundedStringError::Engine) => Err(Exception::throw_type(
            ctx,
            &format!("failed to read {field_name} string"),
        )),
    }
}

/// Win32 per-drive environment overlay (`=C:` entries) supplied by the
/// JS facade from `process.env` writes; values are read bounded.
fn read_env_overlay<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<std::collections::HashMap<String, String>> {
    let mut map = std::collections::HashMap::new();
    let Some(array) = value.as_array() else {
        return Ok(map);
    };
    let count = array_length(ctx, array)?;
    for idx in 0..count {
        let index = u32::try_from(idx)
            .map_err(|_| Exception::throw_range(ctx, "env index out of range"))?;
        let Some(entry) = own_array_element(
            ctx,
            array,
            index,
            "env entries must be plain data properties",
        )?
        else {
            continue;
        };
        let Some(pair) = entry.into_array() else {
            continue;
        };
        let (Some(k_val), Some(v_val)) = (
            own_array_element(ctx, &pair, 0, "env entry key must be a plain data property")?,
            own_array_element(
                ctx,
                &pair,
                1,
                "env entry value must be a plain data property",
            )?,
        ) else {
            continue;
        };
        let key = lite_bounded_path_string(ctx, &k_val, "env key")?;
        let val = lite_bounded_path_string(ctx, &v_val, "env value")?;
        map.insert(key, val);
    }
    Ok(map)
}

fn env_overlay_lookup(
    map: &std::collections::HashMap<String, String>,
    key: &str,
) -> Option<String> {
    if let Some(value) = map.get(key) {
        return Some(value.clone());
    }
    map.iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.clone())
}

/// Path-specific string-array reader (NPATH-19): unlike the child-process
/// reader it has no argument-count cap; each element is read through the
/// bounded reader (single-path cap before allocation) and total bytes
/// are bounded by the path core's aggregate limit, checked
/// incrementally while reading.
fn read_path_string_vec<'js>(ctx: &Ctx<'js>, array: Array<'js>) -> Result<Vec<String>> {
    let count = array_length(ctx, &array)?;
    let mut out = Vec::new();
    out.try_reserve(count.min(1024))
        .map_err(|_| Exception::throw_range(ctx, "args allocation failed"))?;
    let mut total_bytes = 0usize;
    for idx in 0..count {
        let index = u32::try_from(idx)
            .map_err(|_| Exception::throw_range(ctx, "args index out of range"))?;
        let val = own_array_element(
            ctx,
            &array,
            index,
            "args elements must be plain data properties",
        )?
        .ok_or_else(|| Exception::throw_type(ctx, "expected array of strings"))?;
        if !val.is_string() {
            return Err(Exception::throw_type(ctx, "expected array of strings"));
        }
        let text = lite_bounded_path_string(ctx, &val, "path")?;
        total_bytes = total_bytes.saturating_add(text.len());
        if total_bytes > MAX_AGGREGATE_PATH_BYTES {
            return Err(throw_with_code(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                &format!("input exceeds maximum length of {MAX_AGGREGATE_PATH_BYTES} bytes"),
            ));
        }
        out.push(text);
    }
    Ok(out)
}

fn host_path_join<'js>(ctx: Ctx<'js>, is_win: bool, parts: Array<'js>) -> Result<String> {
    let vec = read_path_string_vec(&ctx, parts)?;
    let refs: Vec<&str> = vec.iter().map(String::as_str).collect();
    join(style(is_win), &refs).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_resolve<'js>(
    ctx: Ctx<'js>,
    is_win: bool,
    parts: Array<'js>,
    cwd: Value<'js>,
    env: Value<'js>,
) -> Result<String> {
    let vec = read_path_string_vec(&ctx, parts)?;
    let cwd = lite_bounded_path_string(&ctx, &cwd, "cwd")?;
    let env_map = read_env_overlay(&ctx, &env)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env_map, key);
    let refs: Vec<&str> = vec.iter().map(String::as_str).collect();
    resolve_with_env_lookup(style(is_win), &cwd, &refs, &mut lookup)
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_normalize<'js>(ctx: Ctx<'js>, is_win: bool, p: Value<'js>) -> Result<String> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    normalize(style(is_win), &p).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_relative<'js>(
    ctx: Ctx<'js>,
    is_win: bool,
    from: Value<'js>,
    to: Value<'js>,
    cwd: Value<'js>,
    env: Value<'js>,
) -> Result<String> {
    let from = lite_bounded_path_string(&ctx, &from, "from")?;
    let to = lite_bounded_path_string(&ctx, &to, "to")?;
    let cwd = lite_bounded_path_string(&ctx, &cwd, "cwd")?;
    let env_map = read_env_overlay(&ctx, &env)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env_map, key);
    relative_with_cwd_and_env(style(is_win), &from, &to, Some(&cwd), &mut lookup)
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_dirname<'js>(ctx: Ctx<'js>, is_win: bool, p: Value<'js>) -> Result<String> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    dirname(style(is_win), &p).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_basename<'js>(
    ctx: Ctx<'js>,
    is_win: bool,
    p: Value<'js>,
    suffix: Opt<Value<'js>>,
) -> Result<String> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    let suffix_text = match suffix.0 {
        Some(v) if !v.is_undefined() => Some(lite_bounded_path_string(&ctx, &v, "suffix")?),
        _ => None,
    };
    basename(style(is_win), &p, suffix_text.as_deref()).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_extname<'js>(ctx: Ctx<'js>, is_win: bool, p: Value<'js>) -> Result<String> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    extname(style(is_win), &p).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_parse<'js>(ctx: Ctx<'js>, is_win: bool, p: Value<'js>) -> Result<Object<'js>> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    let parsed = parse(style(is_win), &p).map_err(|e| throw_core_error(&ctx, e))?;
    parsed_path_to_js(&ctx, parsed)
}

fn host_path_format<'js>(ctx: Ctx<'js>, is_win: bool, obj: Object<'js>) -> Result<String> {
    let get_opt = |key: &str| -> Result<String> {
        let v: Value<'js> = obj.get(key)?;
        if v.is_undefined() {
            Ok(String::new())
        } else {
            lite_bounded_path_string(&ctx, &v, key)
        }
    };
    let parsed = ParsedPath {
        root: get_opt("root")?,
        dir: get_opt("dir")?,
        base: get_opt("base")?,
        ext: get_opt("ext")?,
        name: get_opt("name")?,
    };
    format(style(is_win), &parsed).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_is_absolute<'js>(ctx: Ctx<'js>, is_win: bool, p: Value<'js>) -> Result<bool> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    is_absolute(style(is_win), &p).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_matches_glob<'js>(
    ctx: Ctx<'js>,
    is_win: bool,
    p: Value<'js>,
    pattern: Value<'js>,
) -> Result<bool> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    let pattern = lite_bounded_path_string(&ctx, &pattern, "pattern")?;
    matches_glob(style(is_win), &p, &pattern).map_err(|e| throw_core_error(&ctx, e))
}

fn host_path_to_namespaced_path<'js>(
    ctx: Ctx<'js>,
    is_win: bool,
    p: Value<'js>,
    cwd: Value<'js>,
    env: Value<'js>,
) -> Result<String> {
    let p = lite_bounded_path_string(&ctx, &p, "path")?;
    let cwd = lite_bounded_path_string(&ctx, &cwd, "cwd")?;
    let env_map = read_env_overlay(&ctx, &env)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env_map, key);
    to_namespaced_path_with_cwd_and_env(style(is_win), &p, Some(&cwd), &mut lookup)
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_os_info<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx)?;
    obj.set("platform", os_platform())?;
    obj.set("arch", os_arch())?;
    obj.set("EOL", eol())?;
    obj.set("endianness", endianness())?;
    obj.set("type", os_type())?;
    obj.set("machine", machine())?;
    obj.set("cpusCount", cpus_count() as f64)?;
    Ok(obj)
}

/// Reads `key` from this isolate's env store (VaelState store, worker
/// store, or snapshot), returning `None` when no store is installed.
fn lite_store_env_get(ctx: &Ctx<'_>, key: &str) -> Option<String> {
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        return state.env_store.borrow().process_get(key);
    }
    if let Some(state) = ctx.userdata::<NodeCompatState>() {
        if let Some(worker_env) = state.worker_env.as_ref() {
            return worker_env.borrow().process_get(key);
        }
        if let Some(env) = state.process_env.borrow().as_ref() {
            return env.get(key).cloned();
        }
    }
    None
}

fn lite_has_env_store(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<crate::vael::VaelState>().is_some()
        || ctx
            .userdata::<NodeCompatState>()
            .is_some_and(|state| state.worker_env.is_some() || state.process_env.borrow().is_some())
}

fn host_os_homedir(ctx: Ctx<'_>) -> Result<String> {
    // Lossy decoding (NOS-16): Node returns U+FFFD replacements for
    // non-UTF-8 environment bytes instead of throwing. When an env store
    // is installed, HOME resolution follows it (scrubbed/worker envs are
    // respected) instead of the host process environment.
    if lite_has_env_store(&ctx) {
        let path =
            homedir_with_lookup(|key| lite_store_env_get(&ctx, key).map(std::path::PathBuf::from));
        return Ok(path.to_string_lossy().into_owned());
    }
    homedir()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_os_tmpdir(ctx: Ctx<'_>) -> String {
    if lite_has_env_store(&ctx) {
        let path =
            tmpdir_with_lookup(|key| lite_store_env_get(&ctx, key).map(std::path::PathBuf::from));
        return path.to_string_lossy().into_owned();
    }
    tmpdir().to_string_lossy().into_owned()
}

fn host_os_hostname(ctx: Ctx<'_>) -> Result<String> {
    hostname().map_err(|e| throw_core_error(&ctx, e))
}

fn host_os_available_parallelism() -> usize {
    available_parallelism()
}

fn host_os_release() -> String {
    os_release()
}

fn host_os_dev_null() -> &'static str {
    dev_null()
}

fn host_os_user_info<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let info = os_user_info().map_err(|err| throw_core_error(&ctx, err))?;
    let obj = Object::new(ctx)?;
    // `f64` is exact for every `u32`. Casting here keeps ids above `i32::MAX`
    // as JS numbers instead of saturating at `2147483647`.
    obj.set("uid", info.uid as f64)?;
    obj.set("gid", info.gid as f64)?;
    obj.set("username", info.username)?;
    obj.set("homedir", info.homedir)?;
    obj.set("shell", info.shell)?;
    Ok(obj)
}

fn host_os_network_interfaces<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let groups = os_network_interfaces_grouped().map_err(|err| throw_core_error(&ctx, err))?;
    let out = Array::new(ctx.clone())?;
    let mut index = 0usize;
    for (name, infos) in groups {
        for info in infos {
            let row = Array::new(ctx.clone())?;
            row.set(0, name.clone())?;
            row.set(1, info.address)?;
            row.set(2, info.netmask)?;
            row.set(3, info.family)?;
            row.set(4, info.mac)?;
            row.set(5, info.internal)?;
            row.set(6, info.cidr)?;
            row.set(7, info.scope_id)?;
            out.set(index, row)?;
            index += 1;
        }
    }
    Ok(out)
}

fn host_os_cpus<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let out = Array::new(ctx.clone())?;
    for (index, info) in os_cpu_infos().into_iter().enumerate() {
        let times = Object::new(ctx.clone())?;
        times.set("user", info.user_ms as f64)?;
        times.set("nice", info.nice_ms as f64)?;
        times.set("sys", info.sys_ms as f64)?;
        times.set("idle", info.idle_ms as f64)?;
        times.set("irq", info.irq_ms as f64)?;
        let obj = Object::new(ctx.clone())?;
        obj.set("model", info.model)?;
        obj.set(
            "speed",
            if info.speed_mhz.is_finite() && info.speed_mhz > 0.0 {
                info.speed_mhz.round()
            } else {
                0.0
            },
        )?;
        obj.set("times", times)?;
        out.set(index, obj)?;
    }
    Ok(out)
}

fn host_os_totalmem() -> f64 {
    os_totalmem() as f64
}

fn host_os_freemem() -> f64 {
    os_freemem() as f64
}

fn host_os_available_memory() -> f64 {
    match vaeljs_std::os::sysinfo::memory() {
        Ok(memory) => memory.available_bytes as f64,
        Err(_) => os_freemem() as f64,
    }
}

fn host_os_uptime() -> f64 {
    os_uptime()
}

fn host_os_loadavg<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let out = Array::new(ctx.clone())?;
    for (index, value) in os_loadavg().into_iter().enumerate() {
        out.set(index, value)?;
    }
    Ok(out)
}

fn host_os_version() -> String {
    os_version()
}

fn host_os_get_priority(ctx: Ctx<'_>, pid: i32) -> Result<i32> {
    os_get_priority(pid).map_err(|err| throw_errno_error(&ctx, err, "uv_os_getpriority"))
}

fn host_os_set_priority(ctx: Ctx<'_>, pid: i32, priority: i32) -> Result<()> {
    os_set_priority(pid, priority).map_err(|err| throw_errno_error(&ctx, err, "uv_os_setpriority"))
}

fn host_process_info<'js>(
    ctx: Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    stderr: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    stdin_terminal: Option<bool>,
) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    let argv = Array::new(ctx.clone())?;
    let mut args: Vec<String> = std::env::args_os()
        .filter_map(|a| a.into_string().ok())
        .collect();
    if args.is_empty() {
        args.push("vjs-lite".to_owned());
    }
    let argv0 = args[0].clone();
    let exec_path_val = exec_path().unwrap_or_else(|_| argv0.clone());
    if let Some(script_argv) = ctx.userdata::<crate::runtime::ScriptArgv>() {
        args.clone_from(&script_argv.0);
    }
    for (idx, arg) in args.into_iter().enumerate() {
        argv.set(idx, arg)?;
    }
    let exec_argv = Array::new(ctx.clone())?;
    if let Some(exec_argv_values) = ctx.userdata::<crate::runtime::ScriptExecArgv>() {
        for (idx, arg) in exec_argv_values.0.iter().enumerate() {
            exec_argv.set(idx, arg.as_str())?;
        }
    }
    let versions = Object::new(ctx)?;
    versions.set("node", "22.0.0")?;
    versions.set("vaeljs", env!("CARGO_PKG_VERSION"))?;
    versions.set("vjs", env!("CARGO_PKG_VERSION"))?;
    versions.set("quickjs", "quickjs-ng")?;

    obj.set("argv", argv)?;
    obj.set("argv0", argv0)?;
    obj.set("execPath", exec_path_val)?;
    obj.set("execArgv", exec_argv)?;
    obj.set(
        "stdinIsTTY",
        match force_tty {
            Some(forced) => forced,
            None => stdin_terminal.unwrap_or_else(|| std::io::stdin().is_terminal()),
        },
    )?;
    obj.set(
        "stdoutIsTTY",
        crate::runtime::is_stdout_tty(stdout, force_tty, false),
    )?;
    obj.set(
        "stderrIsTTY",
        crate::runtime::is_stderr_tty(stderr, force_tty),
    )?;
    obj.set("pid", pid())?;
    obj.set("platform", os_platform())?;
    obj.set("arch", os_arch())?;
    obj.set("version", "v22.0.0")?;
    obj.set("versions", versions)?;
    obj.set("hasUnixIdentity", process_identity_available())?;
    Ok(obj)
}

fn host_process_exec_path(ctx: Ctx<'_>) -> Result<String> {
    exec_path().map_err(|e| throw_core_error(&ctx, e))
}

fn host_process_write_stdout<'js>(
    ctx: Ctx<'js>,
    sink: Option<&crate::runtime::StdoutSink>,
    data: Value<'js>,
) -> Result<usize> {
    let bytes = read_bytes(&ctx, &data, "expected Uint8Array")?;
    if let Some(sink) = sink {
        return sink
            .write_bytes(&bytes)
            .map_err(|e| Exception::throw_message(&ctx, &e.to_string()));
    }
    write_stdout(&bytes).map_err(|e| throw_core_error(&ctx, e))
}

fn host_process_write_stderr<'js>(
    ctx: Ctx<'js>,
    sink: Option<&crate::runtime::StdoutSink>,
    data: Value<'js>,
) -> Result<usize> {
    let bytes = read_bytes(&ctx, &data, "expected Uint8Array")?;
    if let Some(sink) = sink {
        return sink
            .write_bytes(&bytes)
            .map_err(|e| Exception::throw_message(&ctx, &e.to_string()));
    }
    write_stderr(&bytes).map_err(|e| throw_core_error(&ctx, e))
}

fn host_process_cwd(ctx: Ctx<'_>) -> Result<String> {
    cwd()
        .map_err(|e| throw_core_error(&ctx, e))
        .and_then(|p| path_to_string(&ctx, p))
}

fn host_process_chdir(ctx: Ctx<'_>, dir: String) -> Result<()> {
    if ctx
        .userdata::<NodeCompatState>()
        .is_some_and(|state| state.is_worker)
    {
        // Workers share the process working directory with their parent, so
        // Node makes `process.chdir()` unavailable instead of racing.
        return Err(throw_with_code(
            &ctx,
            Some("TypeError"),
            Some("ERR_WORKER_UNSUPPORTED_OPERATION"),
            "process.chdir() is not supported in workers",
        ));
    }
    {
        let snap = crate::perm_state::snapshot(&ctx);
        crate::perm_state::check_sys_snapshot(
            &snap,
            vaeljs_module_policy::permissions::SysVerb::Control,
            "cwd",
            "chdir",
            "node:process",
            "process.chdir",
        )
        .map_err(|denied| {
            throw_with_code(
                &ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                &format!("Permission denied: {}", denied.verb.name()),
            )
        })?;
    }
    chdir(dir).map_err(|e| throw_core_error(&ctx, e))
}

/// Runtime permission gate for `node:process` env access (Node spelling
/// `ERR_ACCESS_DENIED`).
fn check_node_env(
    ctx: &Ctx<'_>,
    verb: vaeljs_module_policy::permissions::EnvVerb,
    key: &str,
) -> Result<()> {
    let Some(snap) = crate::perm_state::snapshot_from_node_state(ctx) else {
        return Err(throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            &format!(
                "Permission denied: {}",
                vaeljs_module_policy::permissions::Verb::Env(verb).name()
            ),
        ));
    };
    if snap.fast_path {
        return Ok(());
    }
    crate::perm_state::check_env_snapshot(&snap, verb, key, "node:process", "process.env").map_err(
        |denied| {
            throw_with_code(
                ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                &format!("Permission denied: {}", denied.verb.name()),
            )
        },
    )
}

/// Rust permission gate consulted by the trusted `node:fs` facade before
/// it delegates to any host filesystem op. Throws `ERR_ACCESS_DENIED`
/// before any I/O when the engine denies the verb. Host paths go through
/// the anchored checked resolver in Rust.
fn host_fs_permission_gate(
    ctx: Ctx<'_>,
    path: String,
    verb: String,
    namespace: String,
    follow_leaf_allowed: bool,
) -> Result<bool> {
    let Some(snap) = crate::perm_state::snapshot_from_node_state(&ctx) else {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    if snap.fast_path {
        return Ok(true);
    }
    let verb = match verb.as_str() {
        "read" => vaeljs_module_policy::permissions::FsVerb::Read,
        "list" => vaeljs_module_policy::permissions::FsVerb::List,
        "write" => vaeljs_module_policy::permissions::FsVerb::Write,
        "remove" => vaeljs_module_policy::permissions::FsVerb::Remove,
        "metadata" => vaeljs_module_policy::permissions::FsVerb::Metadata,
        "link" => vaeljs_module_policy::permissions::FsVerb::Link,
        "watch" => vaeljs_module_policy::permissions::FsVerb::Watch,
        _ => {
            return Err(throw_with_code(
                &ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:unknown",
            ));
        }
    };
    let in_virtual_fs = ctx
        .userdata::<crate::vael::VaelState>()
        .is_some_and(|s| s.in_virtual_fs);
    let result = if namespace == "npm" {
        crate::perm_state::check_fs_npm_snapshot(&snap, verb, &path, "node:fs", "fsPermissionGate")
    } else if namespace == "virtual" || in_virtual_fs {
        crate::perm_state::check_fs_virtual_snapshot(
            &snap,
            verb,
            &path,
            "node:fs",
            "fsPermissionGate",
        )
    } else {
        crate::perm_state::check_fs_host_snapshot_checked(
            &snap,
            verb,
            &path,
            follow_leaf_allowed,
            "node:fs",
            "fsPermissionGate",
        )
        .map(|_| ())
    };
    result.map(|()| true).map_err(|denied| {
        throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            &format!("Permission denied: {}", denied.verb.name()),
        )
    })
}

/// Retained-descriptor gate for `node:fs` fd operations.
fn host_fs_permission_gate_fd(ctx: Ctx<'_>, fd: f64, verb: String) -> Result<bool> {
    let Some(snap) = crate::perm_state::snapshot_from_node_state(&ctx) else {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    if snap.fast_path {
        return Ok(true);
    }
    let fd = parse_fd_arg(&ctx, fd)?;
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    let Some((path, readable, writable)) = state.fd_table.path_info(fd) else {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    let path_text = path.to_string_lossy().into_owned();
    let check = |verb: vaeljs_module_policy::permissions::FsVerb| {
        crate::perm_state::check_fs_host_snapshot_checked(
            &snap,
            verb,
            &path_text,
            true,
            "node:fs",
            "fsPermissionGateFd",
        )
        .map(|_| ())
        .map_err(|denied| {
            throw_with_code(
                &ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                &format!("Permission denied: {}", denied.verb.name()),
            )
        })
    };
    match verb.as_str() {
        "read" => {
            if !readable {
                return Err(throw_with_code(
                    &ctx,
                    None,
                    Some("ERR_ACCESS_DENIED"),
                    "Permission denied: fs:read",
                ));
            }
            check(vaeljs_module_policy::permissions::FsVerb::Read)?;
        }
        "write" => {
            if !writable {
                return Err(throw_with_code(
                    &ctx,
                    None,
                    Some("ERR_ACCESS_DENIED"),
                    "Permission denied: fs:write",
                ));
            }
            check(vaeljs_module_policy::permissions::FsVerb::Write)?;
        }
        "metadata" => check(vaeljs_module_policy::permissions::FsVerb::Metadata)?,
        "truncate" => {
            check(vaeljs_module_policy::permissions::FsVerb::Write)?;
            check(vaeljs_module_policy::permissions::FsVerb::Metadata)?;
        }
        _ => {
            return Err(throw_with_code(
                &ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:unknown",
            ));
        }
    }
    Ok(true)
}

/// Checked-mode Rust gate for one host path in a QuickJS context.
/// Returns the anchored resolved path to use for the subsequent I/O.
fn lite_fs_check(
    ctx: &Ctx<'_>,
    verb: vaeljs_module_policy::permissions::FsVerb,
    path: &str,
    follow_leaf_allowed: bool,
) -> Result<std::path::PathBuf> {
    let snap = crate::perm_state::snapshot(ctx);
    if snap.fast_path {
        return Ok(std::path::PathBuf::from(path));
    }
    crate::perm_state::check_fs_host_snapshot_checked(
        &snap,
        verb,
        path,
        follow_leaf_allowed,
        "node:fs",
        "fsPermissionGate",
    )
    .map_err(|denied| {
        throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            &format!("Permission denied: {}", denied.verb.name()),
        )
    })
}

/// Directory `renameat` relocates a subtree atomically, beyond
/// per-descendant authorization during the move. Fail closed unless
/// the whole source-tree scope is provably granted.
fn lite_ensure_directory_rename_atomic(ctx: &Ctx<'_>, src: &std::path::Path) -> Result<()> {
    use vaeljs_module_policy::permissions::{PermissionDomain, PermissionState};
    let snap = crate::perm_state::snapshot(ctx);
    if snap.fast_path {
        return Ok(());
    }
    let denied = || {
        throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:remove",
        )
    };
    let Ok(meta) = std::fs::symlink_metadata(src) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Ok(());
    }
    let selector = format!("tree:{}", src.to_string_lossy());
    match snap
        .engine
        .query(PermissionDomain::Fs, None, Some(&selector), &snap.cwd)
    {
        Ok(PermissionState::Granted) => Ok(()),
        _ => Err(denied()),
    }
}

/// Retained-descriptor revocation check enforced inside the Rust fd
/// ops themselves: rechecks the descriptor's tagged anchored path
/// against the live engine. Fails closed when the descriptor carries
/// no tagged path in checked mode.
fn lite_check_fd(ctx: &Ctx<'_>, fd_table: &FdTable, fd: u32, verb: &str) -> Result<()> {
    use vaeljs_module_policy::permissions::FsVerb;
    let snap = crate::perm_state::snapshot(ctx);
    if snap.fast_path {
        return Ok(());
    }
    let denied = |verb_name: &str| {
        throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            &format!("Permission denied: {verb_name}"),
        )
    };
    let Some((path, readable, writable)) = fd_table.path_info(fd) else {
        return Err(denied("fs:read"));
    };
    let path_text = path.to_string_lossy().into_owned();
    let check = |verb: FsVerb| lite_fs_check(ctx, verb, &path_text, true).map(|_| ());
    match verb {
        "read" | "stat" => {
            if verb == "read" && !readable {
                return Err(denied("fs:read"));
            }
            check(FsVerb::Read)
        }
        "write" => {
            if !writable {
                return Err(denied("fs:write"));
            }
            check(FsVerb::Write)
        }
        "metadata" => check(FsVerb::Metadata),
        "truncate" => {
            if !writable {
                return Err(denied("fs:write"));
            }
            check(FsVerb::Write)?;
            check(FsVerb::Metadata)
        }
        _ => Err(denied("fs:read")),
    }
}

fn lite_entry_visible(
    snap: &crate::perm_state::PermSnapshot,
    child: &str,
    is_directory: bool,
) -> bool {
    if snap.fast_path {
        return true;
    }
    crate::perm_state::check_fs_host_snapshot_checked(
        snap,
        vaeljs_module_policy::permissions::FsVerb::List,
        child,
        false,
        "node:fs",
        "fsPermissionGate",
    )
    .is_ok()
        && (is_directory
            || crate::perm_state::check_fs_host_snapshot_checked(
                snap,
                vaeljs_module_policy::permissions::FsVerb::Read,
                child,
                false,
                "node:fs",
                "fsPermissionGate",
            )
            .is_ok())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LiteTreePrewalkMode {
    Cp,
    Rm,
    Move,
}

fn lite_tree_prewalk(
    ctx: &Ctx<'_>,
    src: &std::path::Path,
    dest: Option<&std::path::Path>,
    mode: LiteTreePrewalkMode,
) -> Result<()> {
    let snap = crate::perm_state::snapshot(ctx);
    if snap.fast_path {
        return Ok(());
    }
    let Ok(meta) = std::fs::symlink_metadata(src) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Ok(());
    }
    let denied = |ctx: &Ctx<'_>| {
        throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        )
    };
    let mut stack = vec![src.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // Enumerate from the pinned no-follow descriptor; the
        // mutation that follows re-pins every level.
        let entries = read_dir_checked_nofollow(&dir).map_err(|e| throw_fs_error(ctx, e))?;
        for entry in entries {
            if entry.is_symlink {
                return Err(denied(ctx));
            }
            let child = dir.join(&entry.name);
            let is_dir = entry.is_directory;
            let child_text = child.to_string_lossy().into_owned();
            match mode {
                LiteTreePrewalkMode::Cp => {
                    if is_dir {
                        lite_fs_check(
                            ctx,
                            vaeljs_module_policy::permissions::FsVerb::List,
                            &child_text,
                            false,
                        )?;
                    }
                    lite_fs_check(
                        ctx,
                        vaeljs_module_policy::permissions::FsVerb::Read,
                        &child_text,
                        false,
                    )?;
                }
                LiteTreePrewalkMode::Rm => {
                    lite_fs_check(
                        ctx,
                        vaeljs_module_policy::permissions::FsVerb::Remove,
                        &child_text,
                        false,
                    )?;
                }
                LiteTreePrewalkMode::Move => {
                    lite_fs_check(
                        ctx,
                        vaeljs_module_policy::permissions::FsVerb::Read,
                        &child_text,
                        false,
                    )?;
                    lite_fs_check(
                        ctx,
                        vaeljs_module_policy::permissions::FsVerb::Remove,
                        &child_text,
                        false,
                    )?;
                }
            }
            if let Some(dest) = dest {
                let rel = child.strip_prefix(src).unwrap_or(&child);
                let counterpart = dest.join(rel);
                lite_fs_check(
                    ctx,
                    vaeljs_module_policy::permissions::FsVerb::Write,
                    &counterpart.to_string_lossy(),
                    false,
                )?;
            }
            if is_dir {
                stack.push(child);
            }
        }
    }
    Ok(())
}

fn lite_cp_prewalk(ctx: &Ctx<'_>, src: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    lite_tree_prewalk(ctx, src, Some(dest), LiteTreePrewalkMode::Cp)
}

fn lite_rm_prewalk(ctx: &Ctx<'_>, src: &std::path::Path) -> Result<()> {
    lite_tree_prewalk(ctx, src, None, LiteTreePrewalkMode::Rm)
}

fn lite_move_prewalk(ctx: &Ctx<'_>, src: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    lite_tree_prewalk(ctx, src, Some(dest), LiteTreePrewalkMode::Move)
}

fn lite_symlink_target_check(
    ctx: &Ctx<'_>,
    snap: &crate::perm_state::PermSnapshot,
    target: &str,
    dest_resolved: &std::path::Path,
) -> Result<()> {
    if snap.fast_path {
        return Ok(());
    }
    let parent = dest_resolved
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("/"));
    let target_abs = if std::path::Path::new(target).is_absolute() {
        target.to_owned()
    } else {
        parent.join(target).to_string_lossy().into_owned()
    };
    let resolved = crate::perm_state::resolve_checked_host_path(
        &parent,
        &target_abs,
        vaeljs_module_policy::permissions::FsVerb::Read,
        false,
        "symlink",
    )
    .map_err(|denied| {
        throw_with_code(
            ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            &format!("Permission denied: {}", denied.verb.name()),
        )
    })?;
    let target_text = resolved.to_string_lossy().into_owned();
    lite_fs_check(
        ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &target_text,
        false,
    )?;
    lite_fs_check(
        ctx,
        vaeljs_module_policy::permissions::FsVerb::Link,
        &target_text,
        false,
    )?;
    Ok(())
}

fn host_process_env_gate(ctx: Ctx<'_>, key: String, verb: String) -> Result<bool> {
    let verb = match verb.as_str() {
        "read" => vaeljs_module_policy::permissions::EnvVerb::Read,
        "write" => vaeljs_module_policy::permissions::EnvVerb::Write,
        "remove" => vaeljs_module_policy::permissions::EnvVerb::Remove,
        "list" => vaeljs_module_policy::permissions::EnvVerb::List,
        _ => {
            return Err(throw_with_code(
                &ctx,
                None,
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: env:unknown",
            ));
        }
    };
    check_node_env(&ctx, verb, &key)?;
    Ok(true)
}

/// Aggregate `env:list` gate for `process.env` enumeration.
fn host_process_env_list_gate(ctx: Ctx<'_>) -> Result<bool> {
    let Some(snap) = crate::perm_state::snapshot_from_node_state(&ctx) else {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: env:list",
        ));
    };
    if snap.fast_path {
        return Ok(true);
    }
    // Candidate keys from the same sources as the entries snapshot:
    // zero listable candidates (non-empty universe) fails closed too.
    let candidates: Vec<String> = {
        let vael_keys = ctx.userdata::<crate::vael::VaelState>().map(|state| {
            state
                .env_store
                .borrow()
                .process_entries()
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<String>>()
        });
        vael_keys.unwrap_or_else(|| {
            ctx.userdata::<NodeCompatState>()
                .and_then(|state| {
                    if let Some(worker_env) = state.worker_env.as_ref() {
                        return Some(
                            worker_env
                                .borrow()
                                .process_entries()
                                .into_iter()
                                .map(|(key, _)| key)
                                .collect::<Vec<String>>(),
                        );
                    }
                    state
                        .process_env
                        .borrow()
                        .as_ref()
                        .map(|env| env.keys().cloned().collect::<Vec<String>>())
                })
                .unwrap_or_else(|| env_entries().into_iter().map(|(key, _)| key).collect())
        })
    };
    if crate::perm_state::env_list_gate_denied_snapshot(
        &snap,
        &candidates,
        "node:process",
        "process.env",
    ) {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: env:list",
        ));
    }
    Ok(true)
}

fn host_process_env_get<'js>(ctx: Ctx<'js>, key: String) -> Result<Value<'js>> {
    check_node_env(&ctx, vaeljs_module_policy::permissions::EnvVerb::Read, &key)?;
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        let store = state.env_store.borrow();
        return match store.process_get(&key) {
            Some(value) => Ok(JsString::from_str(ctx.clone(), &value)?.into_value()),
            None => Ok(Value::new_undefined(ctx.clone())),
        };
    }
    if let Some(state) = ctx.userdata::<NodeCompatState>() {
        if let Some(worker_env) = state.worker_env.as_ref() {
            return match worker_env.borrow().process_get(&key) {
                Some(value) => Ok(JsString::from_str(ctx.clone(), &value)?.into_value()),
                None => Ok(Value::new_undefined(ctx.clone())),
            };
        }
        let env = state.process_env.borrow();
        if let Some(env) = env.as_ref() {
            return match env.get(&key) {
                Some(value) => Ok(JsString::from_str(ctx.clone(), value)?.into_value()),
                None => Ok(Value::new_undefined(ctx.clone())),
            };
        }
    }
    if key.is_empty() || key.contains('\0') || key.contains('=') {
        return Ok(Value::new_undefined(ctx));
    }
    match env_get(&key).map_err(|e| throw_core_error(&ctx, e))? {
        Some(v) => Ok(JsString::from_str(ctx, &v)?.into_value()),
        None => Ok(Value::new_undefined(ctx)),
    }
}

/// Direct per-key read for `process.env` cache misses: checks only
/// `env:read` on this single key and reads it straight from the env
/// store, so a read-only grant without `env:list` still resolves
/// `process.env.KEY` (the filtered snapshot cache cannot serve it).
fn host_process_env_get_one<'js>(ctx: Ctx<'js>, key: String) -> Result<Value<'js>> {
    host_process_env_get(ctx, key)
}

fn host_process_env_set<'js>(ctx: Ctx<'js>, key: String, value: String) -> Result<bool> {
    check_node_env(
        &ctx,
        vaeljs_module_policy::permissions::EnvVerb::Write,
        &key,
    )?;
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        let result = state.env_store.borrow_mut().process_set(&key, &value);
        result.map_err(|error| {
            throw_with_code(
                &ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                &error.to_string(),
            )
        })?;
        return Ok(true);
    }
    if let Some(state) = ctx.userdata::<NodeCompatState>()
        && let Some(worker_env) = state.worker_env.as_ref()
    {
        let result = worker_env.borrow_mut().process_set(&key, &value);
        result.map_err(|error| {
            throw_with_code(
                &ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                &error.to_string(),
            )
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn host_process_env_delete<'js>(ctx: Ctx<'js>, key: String) -> Result<bool> {
    check_node_env(
        &ctx,
        vaeljs_module_policy::permissions::EnvVerb::Remove,
        &key,
    )?;
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        state.env_store.borrow_mut().process_delete(&key);
        return Ok(true);
    }
    if let Some(state) = ctx.userdata::<NodeCompatState>()
        && let Some(worker_env) = state.worker_env.as_ref()
    {
        worker_env.borrow_mut().process_delete(&key);
        return Ok(true);
    }
    Ok(false)
}

fn host_process_env_entries<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let vael_entries = ctx
        .userdata::<crate::vael::VaelState>()
        .map(|state| state.env_store.borrow().process_entries());
    let snapshot = vael_entries.or_else(|| {
        ctx.userdata::<NodeCompatState>().and_then(|state| {
            if let Some(worker_env) = state.worker_env.as_ref() {
                return Some(worker_env.borrow().process_entries());
            }
            state.process_env.borrow().as_ref().map(|env| {
                let mut entries: Vec<(String, String)> = env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                entries
            })
        })
    });
    let mut entries = snapshot.unwrap_or_else(env_entries);
    // Scoped enumeration for the JS snapshot cache: only keys allowed by
    // both `env:list` and `env:read` are exposed.
    if let Some(snap) = crate::perm_state::snapshot_from_node_state(&ctx)
        && !snap.fast_path
    {
        entries.retain(|(key, _)| {
            crate::perm_state::check_env_snapshot(
                &snap,
                vaeljs_module_policy::permissions::EnvVerb::List,
                key,
                "node:process",
                "process.env",
            )
            .is_ok()
                && crate::perm_state::check_env_snapshot(
                    &snap,
                    vaeljs_module_policy::permissions::EnvVerb::Read,
                    key,
                    "node:process",
                    "process.env",
                )
                .is_ok()
        });
    }
    let arr = Array::new(ctx.clone())?;
    for (idx, (k, v)) in entries.into_iter().enumerate() {
        let pair = Array::new(ctx.clone())?;
        pair.set(0, k)?;
        pair.set(1, v)?;
        arr.set(idx, pair)?;
    }
    Ok(arr)
}

fn host_process_hrtime_nanos() -> String {
    hrtime_nanos().to_string()
}

fn host_process_hrtime_millis() -> f64 {
    vaeljs_node_core::process::hrtime_millis()
}

fn host_process_epoch_millis() -> f64 {
    vaeljs_node_core::process::hrtime_epoch_millis()
}

fn opt_u32_to_js<'js>(ctx: &Ctx<'js>, value: Option<u32>) -> Value<'js> {
    match value {
        Some(value) => Value::new_number(ctx.clone(), f64::from(value)),
        None => Value::new_undefined(ctx.clone()),
    }
}

fn host_process_getuid<'js>(ctx: Ctx<'js>) -> Value<'js> {
    opt_u32_to_js(&ctx, process_uid())
}

fn host_process_geteuid<'js>(ctx: Ctx<'js>) -> Value<'js> {
    opt_u32_to_js(&ctx, process_euid())
}

fn host_process_getgid<'js>(ctx: Ctx<'js>) -> Value<'js> {
    opt_u32_to_js(&ctx, process_gid())
}

fn host_process_getegid<'js>(ctx: Ctx<'js>) -> Value<'js> {
    opt_u32_to_js(&ctx, process_egid())
}

fn host_process_getgroups<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    let groups = process_groups().map_err(|err| throw_core_error(&ctx, err))?;
    let arr = Array::new(ctx.clone())?;
    for (idx, value) in groups.into_iter().enumerate() {
        arr.set(idx, f64::from(value))?;
    }
    Ok(arr.into_value())
}

fn host_process_hrtime_parts<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let (secs, nanos) = hrtime_parts();
    let out = Array::new(ctx.clone())?;
    out.set(0, secs as f64)?;
    out.set(1, nanos as f64)?;
    Ok(out)
}

fn host_process_env_version(ctx: Ctx<'_>) -> u64 {
    let store_version = if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        state.env_store.borrow().version()
    } else if let Some(state) = ctx.userdata::<NodeCompatState>()
        && let Some(worker_env) = state.worker_env.as_ref()
    {
        worker_env.borrow().version()
    } else {
        0
    };
    // Fold the permission revision in so a `revokeSync` invalidates the JS
    // snapshot cache in `events.js` even when the store itself is unchanged.
    let revision = crate::perm_state::snapshot_from_node_state(&ctx)
        .filter(|snap| !snap.fast_path)
        .map_or(0, |snap| snap.engine.revision());
    store_version.wrapping_add(revision.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn host_process_ppid() -> u32 {
    process_ppid()
}

fn lite_is_worker(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<NodeCompatState>()
        .is_some_and(|state| state.is_worker)
}

fn throw_worker_unsupported(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_with_code(
        ctx,
        Some("TypeError"),
        Some("ERR_WORKER_UNSUPPORTED_OPERATION"),
        message,
    )
}

fn host_process_umask(ctx: Ctx<'_>, mask: Opt<Option<f64>>) -> Result<u32> {
    let mask = mask.0.flatten().map(|value| value as u32);
    let is_worker = lite_is_worker(&ctx);
    if mask.is_some() && is_worker {
        return Err(throw_worker_unsupported(
            &ctx,
            "Setting process.umask() is not supported in workers",
        ));
    }
    process_umask_for_role_fn(is_worker, mask).map_err(|err| throw_errno_error(&ctx, err, "umask"))
}

fn host_process_kill(ctx: Ctx<'_>, pid: i32, signal: i32) -> Result<bool> {
    process_kill_fn(pid, signal)
        .map(|_| true)
        .map_err(|err| throw_errno_error(&ctx, err, "kill"))
}

fn host_process_setuid(ctx: Ctx<'_>, uid: u32) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setuid() is not supported in workers",
        ));
    }
    process_setuid(uid).map_err(|err| throw_errno_error(&ctx, err, "setuid"))
}

fn host_process_setuid_by_name(ctx: Ctx<'_>, name: String) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setuid() is not supported in workers",
        ));
    }
    process_setuid_by_name(&name).map_err(|err| throw_errno_error(&ctx, err, "setuid"))
}

fn host_process_seteuid(ctx: Ctx<'_>, uid: u32) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.seteuid() is not supported in workers",
        ));
    }
    process_seteuid(uid).map_err(|err| throw_errno_error(&ctx, err, "seteuid"))
}

fn host_process_setgid(ctx: Ctx<'_>, gid: u32) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setgid() is not supported in workers",
        ));
    }
    process_setgid(gid).map_err(|err| throw_errno_error(&ctx, err, "setgid"))
}

fn host_process_setgid_by_name(ctx: Ctx<'_>, name: String) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setgid() is not supported in workers",
        ));
    }
    process_setgid_by_name(&name).map_err(|err| throw_errno_error(&ctx, err, "setgid"))
}

fn host_process_setegid(ctx: Ctx<'_>, gid: u32) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setegid() is not supported in workers",
        ));
    }
    process_setegid(gid).map_err(|err| throw_errno_error(&ctx, err, "setegid"))
}

fn host_process_setgroups(ctx: Ctx<'_>, groups: Vec<u32>) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.setgroups() is not supported in workers",
        ));
    }
    process_setgroups(&groups).map_err(|err| throw_errno_error(&ctx, err, "setgroups"))
}

fn host_process_initgroups(ctx: Ctx<'_>, user: String, gid: u32) -> Result<()> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.initgroups() is not supported in workers",
        ));
    }
    process_initgroups(&user, gid).map_err(|err| throw_errno_error(&ctx, err, "initgroups"))
}

fn host_process_thread_cpu_usage<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let (user, system) = process_thread_cpu_times();
    let obj = Object::new(ctx.clone())?;
    obj.set("user", user as f64)?;
    obj.set("system", system as f64)?;
    Ok(obj)
}

fn host_process_constrained_memory() -> f64 {
    process_constrained_memory() as f64
}

fn host_process_resource_usage<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let usage = process_resource_usage();
    let obj = Object::new(ctx.clone())?;
    obj.set("userCPUTime", usage.user_cpu_time_us as f64)?;
    obj.set("systemCPUTime", usage.system_cpu_time_us as f64)?;
    obj.set("maxRSS", usage.max_rss as f64)?;
    obj.set("sharedMemorySize", usage.shared_memory_size as f64)?;
    obj.set("unsharedDataSize", usage.unshared_data_size as f64)?;
    obj.set("unsharedStackSize", usage.unshared_stack_size as f64)?;
    obj.set("minorPageFault", usage.minor_page_faults as f64)?;
    obj.set("majorPageFault", usage.major_page_faults as f64)?;
    obj.set("swappedOut", usage.swapped_out as f64)?;
    obj.set("fsRead", usage.fs_read as f64)?;
    obj.set("fsWrite", usage.fs_write as f64)?;
    obj.set("ipcSent", usage.ipc_sent as f64)?;
    obj.set("ipcReceived", usage.ipc_received as f64)?;
    obj.set("signalsCount", usage.signals_count as f64)?;
    obj.set(
        "voluntaryContextSwitches",
        usage.voluntary_context_switches as f64,
    )?;
    obj.set(
        "involuntaryContextSwitches",
        usage.involuntary_context_switches as f64,
    )?;
    Ok(obj)
}

fn host_process_rss() -> f64 {
    process_resident_bytes() as f64
}

fn host_process_abort(ctx: Ctx<'_>) -> Result<bool> {
    if lite_is_worker(&ctx) {
        return Err(throw_worker_unsupported(
            &ctx,
            "process.abort() is not supported in workers",
        ));
    }
    vaeljs_node_core::tty::restore_all_raw_modes();
    std::process::abort()
}

fn host_process_write_stdout_string<'js>(
    ctx: Ctx<'js>,
    sink: Option<&crate::runtime::StdoutSink>,
    text: String,
) -> Result<()> {
    if let Some(sink) = sink {
        return sink
            .write_bytes(text.as_bytes())
            .map(|_| ())
            .map_err(|e| Exception::throw_message(&ctx, &e.to_string()));
    }
    write_stdout(text.as_bytes())
        .map(|_| ())
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_process_write_stderr_string<'js>(
    ctx: Ctx<'js>,
    sink: Option<&crate::runtime::StdoutSink>,
    text: String,
) -> Result<()> {
    if let Some(sink) = sink {
        return sink
            .write_bytes(text.as_bytes())
            .map(|_| ())
            .map_err(|e| Exception::throw_message(&ctx, &e.to_string()));
    }
    write_stderr(text.as_bytes())
        .map(|_| ())
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_process_read_stdin<'js>(ctx: Ctx<'js>, max_bytes: usize) -> Result<Value<'js>> {
    let cap = max_bytes.min(1024 * 1024);
    if cap == 0 {
        return Ok(Value::new_null(ctx.clone()));
    }
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    {
        let custom_stdin = ctx
            .userdata::<NodeCompatState>()
            .and_then(|state| state.custom_stdin.clone());
        if let Some(stdin) = custom_stdin {
            if stdin.is_host_stdin() && !vaeljs_node_core::tty::poll_readable(0, 0) {
                return Ok(Value::new_null(ctx));
            }
            return match stdin.read(cap) {
                Ok(bytes) => Ok(TypedArray::<u8>::new(ctx, bytes)?.into_value()),
                Err(_) => Ok(Value::new_null(ctx)),
            };
        }
    }
    // No embedder stdin: gate fd 0 (piped stdin is not a TTY) with a
    // zero-timeout poll, then read via std::io stdin.
    if !vaeljs_node_core::tty::poll_readable(0, 0) {
        return Ok(Value::new_null(ctx));
    }
    {
        use std::io::Read as _;
        let handle = std::io::stdin();
        let mut buf = vec![0u8; cap];
        return match handle.lock().read(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                Ok(TypedArray::<u8>::new(ctx, buf)?.into_value())
            }
            Err(_) => Ok(Value::new_null(ctx)),
        };
    }
}

/// Validates a JS-number fd without i32 wraparound (SEC-C1).
fn validated_tty_fd(fd: f64) -> Option<i32> {
    if !fd.is_finite() || fd.fract() != 0.0 || fd < 0.0 || fd > f64::from(i32::MAX) {
        return None;
    }
    Some(fd as i32)
}

/// Whether a custom embedder sink/capture owns this standard descriptor.
fn lite_tty_fd_blocked(ctx: &Ctx<'_>, fd: i32, stdout_custom: bool, stderr_custom: bool) -> bool {
    match fd {
        0 => {
            #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
            {
                ctx.userdata::<NodeCompatState>()
                    .and_then(|state| state.custom_stdin.clone())
                    .is_some_and(|stdin| !stdin.is_host_stdin())
            }
            #[cfg(not(all(feature = "vael-stdio", not(target_arch = "wasm32"))))]
            {
                let _ = ctx;
                false
            }
        }
        1 => stdout_custom,
        2 => stderr_custom,
        _ => false,
    }
}

fn host_tty_window_size<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    stdout_custom: bool,
    stderr_custom: bool,
) -> Result<Value<'js>> {
    let Some(fd) = validated_tty_fd(fd) else {
        return Ok(Value::new_null(ctx.clone()));
    };
    if lite_tty_fd_blocked(&ctx, fd, stdout_custom, stderr_custom) {
        return Ok(Value::new_null(ctx));
    }
    match vaeljs_node_core::tty::window_size(i64::from(fd)) {
        Some((cols, rows)) => {
            let out = Array::new(ctx.clone())?;
            out.set(0, f64::from(cols))?;
            out.set(1, f64::from(rows))?;
            Ok(out.into_value())
        }
        None => Ok(Value::new_null(ctx)),
    }
}

fn host_tty_set_raw_mode(
    ctx: Ctx<'_>,
    fd: f64,
    raw: bool,
    stdout_custom: bool,
    stderr_custom: bool,
) -> bool {
    let Some(fd) = validated_tty_fd(fd) else {
        return false;
    };
    if lite_tty_fd_blocked(&ctx, fd, stdout_custom, stderr_custom) {
        return false;
    }
    if raw {
        // Per-runtime stream counting: acquire the one global lease only
        // on this runtime's 0 -> 1 transition; further streams sharing the
        // fd just increment the local count.
        let Some(state) = ctx.userdata::<NodeCompatState>() else {
            return vaeljs_node_core::tty::acquire_raw_mode(fd);
        };
        let existing = state.raw_mode_fds.borrow().get(&fd).copied().unwrap_or(0);
        if existing == 0 && !vaeljs_node_core::tty::acquire_raw_mode(fd) {
            return false;
        }
        let mut fds = state.raw_mode_fds.borrow_mut();
        let count = fds.entry(fd).or_insert(0);
        match count.checked_add(1) {
            Some(next) => {
                *count = next;
                true
            }
            None => false,
        }
    } else {
        // Only this runtime's own acquisitions count: decrement if held,
        // and release the global lease only when the count reaches zero.
        // A sibling runtime with count 0 is a no-op.
        let held = ctx
            .userdata::<NodeCompatState>()
            .map(|state| state.raw_mode_fds.borrow().get(&fd).copied().unwrap_or(0))
            .unwrap_or(0);
        if held == 0 {
            return true;
        }
        if held > 1 {
            if let Some(state) = ctx.userdata::<NodeCompatState>() {
                let mut fds = state.raw_mode_fds.borrow_mut();
                if let Some(count) = fds.get_mut(&fd) {
                    *count = held - 1;
                }
            }
            return true;
        }
        let ok = vaeljs_node_core::tty::release_raw_mode_lease(fd);
        if ok && let Some(state) = ctx.userdata::<NodeCompatState>() {
            state.raw_mode_fds.borrow_mut().remove(&fd);
        }
        ok
    }
}

fn host_tty_restore_all_raw_modes(ctx: Ctx<'_>) -> bool {
    if let Some(state) = ctx.userdata::<NodeCompatState>() {
        for (fd, count) in std::mem::take(&mut *state.raw_mode_fds.borrow_mut()) {
            if count > 0 {
                vaeljs_node_core::tty::release_raw_mode_lease(fd);
            }
        }
    }
    true
}

fn host_tty_read<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    max_bytes: usize,
    stdout_custom: bool,
    stderr_custom: bool,
) -> Result<Value<'js>> {
    let Some(fd) = validated_tty_fd(fd) else {
        return Ok(Value::new_null(ctx.clone()));
    };
    if lite_tty_fd_blocked(&ctx, fd, stdout_custom, stderr_custom) {
        return Ok(Value::new_null(ctx));
    }
    let cap = max_bytes.min(1024 * 1024);
    if cap == 0 {
        return Ok(Value::new_null(ctx.clone()));
    }
    match vaeljs_node_core::tty::read_fd_polled(fd, cap) {
        Some(bytes) => Ok(TypedArray::<u8>::new(ctx, bytes)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

fn host_tty_write<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    data: Value<'js>,
    stdout_custom: bool,
    stderr_custom: bool,
) -> Result<()> {
    let bytes = read_bytes(&ctx, &data, "expected Uint8Array")?;
    let Some(fd) = validated_tty_fd(fd) else {
        return Err(throw_with_code(
            &ctx,
            Some("Error"),
            Some("ENOTTY"),
            "fd is not a terminal",
        ));
    };
    if lite_tty_fd_blocked(&ctx, fd, stdout_custom, stderr_custom) {
        return Err(throw_with_code(
            &ctx,
            Some("Error"),
            Some("ENOTTY"),
            "fd is owned by a custom host I/O sink",
        ));
    }
    vaeljs_node_core::tty::write_fd(fd, &bytes)
        .map(|_| ())
        .map_err(|err| throw_core_error(&ctx, err))
}

fn host_process_register_lifecycle<'js>(ctx: Ctx<'js>, hooks: Object<'js>) -> Result<()> {
    let read_fn = |name: &str| -> Option<Persistent<Function<'static>>> {
        let value: Value<'_> = hooks.get(name).ok()?;
        let func = value.into_function()?;
        Some(Persistent::save(&ctx, func))
    };
    let uncaught = read_fn("uncaught");
    let unhandled = read_fn("unhandled");
    let finish = read_fn("finish");
    let finish_fatal = read_fn("finishFatal");
    let signal = read_fn("signal");
    // The factory runs before NodeCompatState is stored; park the
    // dispatchers in a pending slot that construction then moves over.
    if let Some(state) = ctx.userdata::<NodeCompatState>() {
        *state.lifecycle_uncaught.borrow_mut() = uncaught;
        *state.lifecycle_unhandled.borrow_mut() = unhandled;
        *state.lifecycle_finish.borrow_mut() = finish;
        *state.lifecycle_finish_fatal.borrow_mut() = finish_fatal;
        *state.lifecycle_signal.borrow_mut() = signal;
        return Ok(());
    }
    let pending = PendingProcessLifecycle {
        uncaught: RefCell::new(uncaught),
        unhandled: RefCell::new(unhandled),
        finish: RefCell::new(finish),
        finish_fatal: RefCell::new(finish_fatal),
        signal: RefCell::new(signal),
    };
    let _ = ctx.store_userdata(pending);
    Ok(())
}

fn host_process_signal_subscribe(ctx: Ctx<'_>, name: String) -> bool {
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    {
        let confined = ctx
            .userdata::<crate::vael::VaelState>()
            .is_some_and(|state| state.in_virtual_fs)
            || ctx
                .userdata::<NodeCompatState>()
                .is_some_and(|state| state.is_worker);
        if confined {
            return false;
        }
        let Some(signal) = vaeljs_std::os::signals::Signal::from_name(&name) else {
            return false;
        };
        let Some(state) = ctx.userdata::<NodeCompatState>() else {
            return false;
        };
        if state.signal_subscriptions.borrow().contains_key(&name) {
            return true;
        }
        let pending = std::sync::Arc::clone(&state.signal_pending);
        match vaeljs_std::os::signals::subscribe(
            signal,
            std::sync::Arc::new(move |sig| {
                let mut pending = pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if pending.len() < MAX_PENDING_PROCESS_SIGNALS {
                    pending.push_back(sig);
                }
            }),
        ) {
            Ok(subscription) => {
                state
                    .signal_subscriptions
                    .borrow_mut()
                    .insert(name, subscription);
                true
            }
            Err(_) => false,
        }
    }
    #[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
    {
        let _ = (ctx, name);
        false
    }
}

fn host_process_signal_unsubscribe(ctx: Ctx<'_>, name: String) -> bool {
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    {
        let Some(state) = ctx.userdata::<NodeCompatState>() else {
            return false;
        };
        state
            .signal_subscriptions
            .borrow_mut()
            .remove(&name)
            .is_some()
    }
    #[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
    {
        let _ = (ctx, name);
        false
    }
}

/// Calls one registered lifecycle dispatcher; `true` when it was invoked
/// and reported the event handled.
fn call_lifecycle_dispatcher<'js>(
    ctx: &Ctx<'js>,
    slot: &std::cell::RefCell<Option<Persistent<Function<'static>>>>,
    args: (Value<'js>,),
) -> bool {
    let saved = slot.borrow().clone();
    let Some(saved) = saved else {
        return false;
    };
    let Ok(func) = saved.restore(ctx) else {
        return false;
    };
    match func.call::<_, Value<'js>>(args) {
        Ok(value) => {
            clear_pending_exception(ctx);
            value.as_bool().unwrap_or(false)
        }
        Err(_) => {
            clear_pending_exception(ctx);
            false
        }
    }
}

/// Dispatches an uncaught exception to the JS `node:process` listeners.
pub(super) fn dispatch_process_uncaught<'js>(ctx: &Ctx<'js>, err: Value<'js>) -> bool {
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return false;
    };
    call_lifecycle_dispatcher(ctx, &state.lifecycle_uncaught, (err,))
}

/// Dispatches an unhandled rejection to the JS `node:process` listeners.
pub(super) fn dispatch_process_unhandled<'js>(
    ctx: &Ctx<'js>,
    reason: Value<'js>,
    promise: Value<'js>,
) -> bool {
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return false;
    };
    let saved = state.lifecycle_unhandled.borrow().clone();
    let Some(saved) = saved else {
        return false;
    };
    let Ok(func) = saved.restore(ctx) else {
        return false;
    };
    match func.call::<_, Value<'js>>((reason, promise)) {
        Ok(value) => {
            clear_pending_exception(ctx);
            value.as_bool().unwrap_or(false)
        }
        Err(_) => {
            clear_pending_exception(ctx);
            false
        }
    }
}

/// Emits `beforeExit`/`exit` (or only `exit` when `fatal`) through JS.
pub(super) fn dispatch_process_finish(ctx: &Ctx<'_>, fatal: bool) -> bool {
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return false;
    };
    let slot = if fatal {
        &state.lifecycle_finish_fatal
    } else {
        &state.lifecycle_finish
    };
    let saved = slot.borrow().clone();
    let Some(saved) = saved else {
        return false;
    };
    let Ok(func) = saved.restore(ctx) else {
        return false;
    };
    let _ = func.call::<_, Value<'_>>(());
    clear_pending_exception(ctx);
    true
}

/// Dispatches every queued OS signal to the JS `node:process` listeners.
pub(super) fn dispatch_pending_process_signals(ctx: &Ctx<'_>) -> bool {
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return false;
    };
    let names: Vec<String> = {
        let mut guard = state
            .signal_pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .drain(..)
            .map(|signal| signal.as_str().to_owned())
            .collect()
    };
    if names.is_empty() {
        return false;
    }
    let saved = state.lifecycle_signal.borrow().clone();
    let Some(saved) = saved else {
        return true;
    };
    let Ok(func) = saved.restore(ctx) else {
        return true;
    };
    let mut dispatched = false;
    for name in &names {
        dispatched = true;
        let Ok(value) = rquickjs::String::from_str(ctx.clone(), name) else {
            continue;
        };
        let _: Result<Value<'_>> = func.call((value,));
        clear_pending_exception(ctx);
    }
    dispatched
}

fn host_buffer_encode<'js>(ctx: Ctx<'js>, bytes: Value<'js>, encoding: String) -> Result<String> {
    let enc = parse_encoding(&ctx, &encoding)?;
    // `with_uint8_array_bytes` accepts valid non-shared resizable views.
    // The fallible encode returns a pure Rust result from inside the
    // borrow; any JS error is constructed only after the borrow ends.
    let encoded = with_uint8_array_bytes(&ctx, &bytes, "expected Uint8Array", |slice| {
        Ok(buf_try_encode(slice, enc))
    })?;
    encoded.map_err(|e| throw_core_error(&ctx, e))
}

fn host_buffer_decode<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    encoding: String,
) -> Result<TypedArray<'js, u8>> {
    let enc = parse_encoding(&ctx, &encoding)?;
    // Lossy UTF-16 -> UTF-8 conversion (lone surrogates become U+FFFD)
    // instead of rquickjs' strict String conversion, which throws on any
    // lone surrogate. The JS layer handles the encodings where lone
    // surrogates carry distinct semantics (utf16le/latin1/ascii).
    let input = lite_bounded_url_string(&ctx, &input, "input", MAX_DECODE_INPUT_BYTES)?;
    let decoded = buf_decode(&input, enc).map_err(|e| throw_core_error(&ctx, e))?;
    TypedArray::<u8>::new(ctx, decoded)
}

/// Bounded-output lenient base64 decode for `Buffer#write` prefix
/// semantics (see the V8 counterpart): streaming native decode that
/// stops at `=` or `max_bytes`.
///
/// Rope bound, established before any string contents are touched:
/// `max == 0` returns empty in O(1) with zero string access, and
/// `js_string_utf16_len` reads the string's length in O(1) without
/// copying or flattening it. If that total exceeds
/// [`base64_bounded_scan_budget`] the op rejects with
/// `ERR_OUT_OF_RANGE` before any `JS_ToCStringLenUTF16` flattening,
/// so a tiny write facing a huge junk prefix (e.g. a concatenated
/// rope) rejects cleanly without walking it. Only once
/// `total <= scan_budget` is proven does the op read contents: the
/// bounded input is converted in ONE `JS_ToCStringLenUTF16` call
/// directly on `input`, flattening at most `scan_budget` code units
/// once in C, then streamed through [`Base64BoundedDecoder`] in
/// 4 KiB stack chunks (`<= 0x7F` as ASCII, every unit above as the
/// decoder-ignored sentinel `0xFF`), stopping immediately when the
/// decoder reports done at `=` or `max_bytes`. The C buffer is
/// released with `JS_FreeCStringUTF16` on every path.
fn host_buffer_decode_base64_bounded<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    max_bytes: f64,
) -> Result<TypedArray<'js, u8>> {
    let max = if max_bytes.is_finite() && max_bytes > 0.0 {
        max_bytes as usize
    } else {
        0
    };
    if max == 0 {
        return TypedArray::<u8>::new(ctx, Vec::new());
    }
    if !input.is_string() {
        return Err(Exception::throw_type(&ctx, "input must be a string"));
    }
    // O(1) length read: never flattens the rope or copies contents.
    let total = crate::native::js_string_utf16_len(&ctx, &input)
        .ok_or_else(|| Exception::throw_type(&ctx, "input must be a string"))?;
    let scan_budget = base64_bounded_scan_budget(max);
    if total > scan_budget {
        return Err(throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "base64 input exceeds the bounded non-flat traversal budget",
        ));
    }
    let mut decoder = Base64BoundedDecoder::new(max);
    // `total <= scan_budget` is proven above, so this single
    // conversion flattens at most `scan_budget` code units, once.
    let mut length: qjs::size_t = 0;
    let raw =
        unsafe { qjs::JS_ToCStringLenUTF16(ctx.as_raw().as_ptr(), &mut length, input.as_raw()) };
    if raw.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(Exception::throw_type(&ctx, "failed to read input string"));
    }
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units
    // valid until `JS_FreeCStringUTF16` below.
    let units = unsafe { std::slice::from_raw_parts(raw, length as usize) };
    let mut push_error: Option<NodeCoreError> = None;
    for chunk in units.chunks(4096) {
        let mut bytes = [0u8; 4096];
        for (index, unit) in chunk.iter().enumerate() {
            bytes[index] = if *unit <= 0x7f { *unit as u8 } else { 0xff };
        }
        match decoder.push_bytes(&bytes[..chunk.len()]) {
            Ok(true) => break,
            Ok(false) => {}
            Err(err) => {
                push_error = Some(err);
                break;
            }
        }
    }
    unsafe { qjs::JS_FreeCStringUTF16(ctx.as_raw().as_ptr(), raw) };
    if let Some(err) = push_error {
        return Err(throw_core_error(&ctx, err));
    }
    let decoded = decoder.finish().map_err(|e| throw_core_error(&ctx, e))?;
    TypedArray::<u8>::new(ctx, decoded)
}

fn host_buffer_byte_length<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    encoding: String,
) -> Result<usize> {
    let enc = parse_encoding(&ctx, &encoding)?;
    let input = lite_bounded_url_string(&ctx, &input, "input", MAX_DECODE_INPUT_BYTES)?;
    buf_byte_length(&input, enc).map_err(|e| throw_core_error(&ctx, e))
}

fn host_buffer_encode_utf16<'js>(ctx: Ctx<'js>, bytes: Value<'js>) -> Result<Value<'js>> {
    // Pure-Rust extraction failures, converted to JS errors after the
    // borrow ends (never constructed inside the callback).
    enum Utf16CopyErr {
        TooLarge(usize),
        AllocFailed,
    }
    // `with_uint8_array_bytes` accepts valid non-shared resizable views.
    // Inside the borrow we only extract an owned `Vec<u16>` via the
    // fallible `try_reserve_exact` in `utf16le_units`.
    let copied = with_uint8_array_bytes(&ctx, &bytes, "expected Uint8Array", |slice| {
        if slice.len() / 2 > MAX_STRING_LENGTH {
            return Ok(Err(Utf16CopyErr::TooLarge(slice.len() / 2)));
        }
        Ok(match utf16le_units(slice) {
            Ok(units) => Ok(units),
            Err(_) => Err(Utf16CopyErr::AllocFailed),
        })
    })?;
    let units = match copied {
        Ok(units) => units,
        Err(Utf16CopyErr::TooLarge(actual)) => {
            return Err(throw_core_error(
                &ctx,
                NodeCoreError::InputTooLarge {
                    limit: MAX_STRING_LENGTH,
                    actual: Some(actual),
                },
            ));
        }
        Err(Utf16CopyErr::AllocFailed) => {
            return Err(Exception::throw_range(&ctx, "buffer allocation failed"));
        }
    };
    // The borrow has ended; only now call into the engine.
    // SAFETY: `units` is a live, initialized UTF-16 buffer for the
    // duration of the call; the result is a fresh JS string.
    let raw = unsafe {
        qjs::JS_NewStringUTF16(
            ctx.as_raw().as_ptr(),
            units.as_ptr(),
            units.len() as qjs::size_t,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        if ctx.has_exception() {
            let exc = ctx.catch();
            return Err(ctx.throw(exc));
        }
        return Err(Exception::throw_range(
            &ctx,
            "Cannot create a string longer than the maximum length",
        ));
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn host_buffer_compare<'js>(ctx: Ctx<'js>, a: Value<'js>, b: Value<'js>) -> Result<i32> {
    // Zero-copy, two phases: validate and root BOTH views first
    // (non-shared, non-detached, non-out-of-bounds, no raw pointer
    // extracted yet), then fetch both raw pointers consecutively and
    // compare the two live slices directly with zero engine calls or
    // JS re-entry in between.
    with_two_uint8_array_bytes(&ctx, &a, &b, "expected Uint8Array", |a_slice, b_slice| {
        Ok(match a_slice.cmp(b_slice) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        })
    })
}

fn host_buffer_is_utf8<'js>(ctx: Ctx<'js>, bytes: Value<'js>) -> Result<bool> {
    with_uint8_array_bytes(&ctx, &bytes, "expected Uint8Array", |slice| {
        Ok(buf_is_utf8(slice))
    })
}

fn host_buffer_is_ascii<'js>(ctx: Ctx<'js>, bytes: Value<'js>) -> Result<bool> {
    with_uint8_array_bytes(&ctx, &bytes, "expected Uint8Array", |slice| {
        Ok(buf_is_ascii(slice))
    })
}

fn lite_bounded_url_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    field_name: &str,
    max_bytes: usize,
) -> Result<String> {
    match crate::native::js_string_to_bounded_utf8(ctx, value, max_bytes) {
        Ok(s) => Ok(s),
        Err(crate::native::BoundedStringError::NotString) => Err(Exception::throw_type(
            ctx,
            &format!("{field_name} must be a string"),
        )),
        Err(crate::native::BoundedStringError::TooLarge) => Err(throw_core_error(
            ctx,
            NodeCoreError::InputTooLarge {
                limit: max_bytes,
                actual: None,
            },
        )),
        Err(crate::native::BoundedStringError::Engine) => Err(Exception::throw_type(
            ctx,
            &format!("failed to read {field_name} string"),
        )),
    }
}

fn host_url_file_to_path<'js>(
    ctx: Ctx<'js>,
    url_val: Value<'js>,
    windows: Opt<Option<bool>>,
) -> Result<String> {
    let url_str =
        lite_bounded_url_string(&ctx, &url_val, "url", vaeljs_node_core::url::MAX_URL_BYTES)?;
    file_url_to_path_with_windows(&url_str, windows.0.flatten())
        .map_err(|e| throw_core_error(&ctx, e))
        .and_then(|p| path_to_string(&ctx, p))
}

fn host_url_file_to_path_buffer<'js>(
    ctx: Ctx<'js>,
    url_val: Value<'js>,
    windows: Opt<Option<bool>>,
) -> Result<TypedArray<'js, u8>> {
    let url_str =
        lite_bounded_url_string(&ctx, &url_val, "url", vaeljs_node_core::url::MAX_URL_BYTES)?;
    let bytes = file_url_to_path_bytes_with_windows(&url_str, windows.0.flatten())
        .map_err(|e| throw_core_error(&ctx, e))?;
    TypedArray::new(ctx, bytes)
}

fn host_url_path_to_file<'js>(
    ctx: Ctx<'js>,
    path_val: Value<'js>,
    windows: Opt<Option<bool>>,
) -> Result<String> {
    let path_str = lite_bounded_url_string(
        &ctx,
        &path_val,
        "path",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    path_to_file_url_with_windows(&path_str, windows.0.flatten())
        .map_err(|e| throw_core_error(&ctx, e))
}

fn host_url_domain_to_ascii<'js>(ctx: Ctx<'js>, domain_val: Value<'js>) -> Result<String> {
    let domain = lite_bounded_url_string(
        &ctx,
        &domain_val,
        "domain",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    domain_to_ascii(&domain).map_err(|e| throw_core_error(&ctx, e))
}

fn host_url_domain_to_unicode<'js>(ctx: Ctx<'js>, domain_val: Value<'js>) -> Result<String> {
    let domain = lite_bounded_url_string(
        &ctx,
        &domain_val,
        "domain",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    domain_to_unicode(&domain).map_err(|e| throw_core_error(&ctx, e))
}

#[cfg(feature = "npm")]
pub(super) struct NpmFsLoader(pub Rc<crate::npm_loader::NpmLoader>);

// SAFETY: the loader has no QuickJS-lifetime-bound fields.
#[cfg(feature = "npm")]
unsafe impl<'js> JsLifetime<'js> for NpmFsLoader {
    type Changed<'to> = Self;
}

#[cfg(feature = "npm")]
fn with_npm_fs_entry<T>(
    ctx: &Ctx<'_>,
    path: &str,
    operation: impl FnOnce(
        vaeljs_npm::virtual_fs::VirtualEntry<'_>,
    ) -> std::result::Result<T, vaeljs_npm::virtual_fs::VirtualFsError>,
) -> Result<T> {
    let result = ctx
        .userdata::<NpmFsLoader>()
        .ok_or(vaeljs_npm::virtual_fs::VirtualFsError::NotFound)
        .and_then(|loader| loader.0.with_virtual_entry(path, operation));
    result.map_err(|error| throw_with_code(ctx, None, Some(error.code()), &error.to_string()))
}

#[cfg(feature = "npm")]
fn npm_fs_json<'js>(
    ctx: &Ctx<'js>,
    json: std::result::Result<String, serde_json::Error>,
) -> Result<Value<'js>> {
    let text = json
        .map_err(|_| Exception::throw_internal(ctx, "cannot serialize npm filesystem metadata"))?;
    ctx.json_parse(text)
}

fn host_fs_read_file_sync<'js>(ctx: Ctx<'js>, path: String) -> Result<TypedArray<'js, u8>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?;
    let options = ReadOptions {
        max_bytes: Some(DEFAULT_MAX_FS_READ_BYTES),
    };
    let bytes = if crate::perm_state::snapshot(&ctx).fast_path {
        read_file(resolved, options).map_err(|e| throw_fs_error(&ctx, e))?
    } else {
        read_file_checked_nofollow(&resolved, options).map_err(|e| throw_fs_error(&ctx, e))?
    };
    TypedArray::<u8>::new(ctx, bytes)
}

fn parse_write_file_flags(ctx: &Ctx<'_>, flags: Opt<Value<'_>>) -> Result<(bool, bool, bool, u32)> {
    let (mut create, mut create_new, mut truncate, mut open_flags) = (true, false, true, 0u32);
    if let Some(value) = flags.0
        && value.is_object()
    {
        let obj = value.as_object().ok_or(rquickjs::Error::Unknown)?;
        if let Some(v) = obj.get::<_, Option<bool>>("create")? {
            create = v;
        }
        if let Some(v) = obj.get::<_, Option<bool>>("createNew")? {
            create_new = v;
        }
        if let Some(v) = obj.get::<_, Option<bool>>("truncate")? {
            truncate = v;
        }
        if let Some(v) = obj.get::<_, Option<u32>>("openFlags")? {
            open_flags = v;
        }
    }
    let _ = ctx;
    Ok((create, create_new, truncate, open_flags))
}

fn host_fs_write_file_sync<'js>(
    ctx: Ctx<'js>,
    path: String,
    data: Value<'js>,
    append: bool,
    mode: u32,
    flags: Opt<Value<'js>>,
) -> Result<()> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    let (create, create_new, truncate, open_flags) = parse_write_file_flags(&ctx, flags)?;
    let bytes = read_bytes(&ctx, &data, "data must be a Uint8Array")?;
    let opts = WriteOptions {
        create,
        create_new,
        append,
        truncate,
        open_flags,
    };
    let path_buf = std::path::PathBuf::from(&path);
    if crate::perm_state::snapshot(&ctx).fast_path {
        write_file_with_creation_mode(path, &bytes, opts, mode).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        write_file_checked_nofollow(&path_buf, &bytes, opts, mode)
            .map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_exists_sync(ctx: Ctx<'_>, path: String) -> Result<bool> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    exists(path).map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_stat_sync<'js>(ctx: Ctx<'js>, path: String, follow: bool) -> Result<Object<'js>> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        !follow,
    )?
    .to_string_lossy()
    .into_owned();
    let path_buf = std::path::PathBuf::from(&path);
    let info = if crate::perm_state::snapshot(&ctx).fast_path {
        if follow {
            stat(path).map_err(|e| throw_fs_error(&ctx, e))?
        } else {
            lstat(path).map_err(|e| throw_fs_error(&ctx, e))?
        }
    } else {
        stat_checked_nofollow(&path_buf, follow).map_err(|e| throw_fs_error(&ctx, e))?
    };
    stat_to_js(&ctx, info)
}

fn host_fs_readdir_sync<'js>(ctx: Ctx<'js>, path: String) -> Result<Array<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let resolved_text = resolved.to_string_lossy().into_owned();
    let snap = crate::perm_state::snapshot(&ctx);
    let entries = if snap.fast_path {
        read_dir(&resolved_text)
    } else {
        read_dir_checked_nofollow(&resolved)
    }
    .map_err(|e| throw_fs_error(&ctx, e))?;
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            let child = std::path::Path::new(&resolved_text).join(&entry.name);
            lite_entry_visible(&snap, &child.to_string_lossy(), entry.is_directory)
        })
        .collect();
    dir_entries_to_js(&ctx, entries, &resolved_text)
}

fn recursive_entries_to_js<'js>(
    ctx: &Ctx<'js>,
    entries: Vec<vaeljs_node_core::fs::RecursiveDirEntry>,
) -> Result<Array<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        item.set_prototype(None)?;
        item.set("name", entry.name)?;
        item.set("relativePath", entry.relative_path)?;
        item.set("parentPath", entry.parent_path)?;
        item.set("isFile", entry.is_file)?;
        item.set("isDirectory", entry.is_directory)?;
        item.set("isSymbolicLink", entry.is_symlink)?;
        arr.set(idx, item)?;
    }
    Ok(arr)
}

fn host_fs_readdir_recursive_sync<'js>(ctx: Ctx<'js>, path: String) -> Result<Array<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let snap = crate::perm_state::snapshot(&ctx);
    let resolved_text = resolved.to_string_lossy().into_owned();
    let entries = if snap.fast_path {
        read_dir_recursive(&resolved_text)
    } else {
        read_dir_recursive_checked_nofollow(&resolved)
    }
    .map_err(|e| throw_fs_error(&ctx, e))?;
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            let child = std::path::Path::new(&resolved_text).join(&entry.relative_path);
            lite_entry_visible(&snap, &child.to_string_lossy(), entry.is_directory)
        })
        .collect();
    recursive_entries_to_js(&ctx, entries)
}

fn host_fs_utimes_sync(ctx: Ctx<'_>, path: String, atime: f64, mtime: f64) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        utimes(resolved, atime, mtime).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        utimes_checked_nofollow(&resolved, atime, mtime, true).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_mkdir_sync(ctx: Ctx<'_>, path: String, recursive: bool, mode: u32) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        mkdir_with_mode(
            resolved.to_string_lossy().into_owned(),
            recursive,
            Some(mode & 0o7777),
        )
        .map_err(|e| throw_fs_error(&ctx, e))
    } else {
        mkdir_checked_nofollow(&resolved, recursive, Some(mode & 0o7777))
            .map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_rm_sync(ctx: Ctx<'_>, path: String, recursive: bool, force: bool) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if recursive {
        lite_rm_prewalk(&ctx, &resolved)?;
    }
    let result = if crate::perm_state::snapshot(&ctx).fast_path {
        remove(
            resolved.to_string_lossy().into_owned(),
            RemoveOptions { recursive },
        )
    } else {
        remove_checked_nofollow(&resolved, RemoveOptions { recursive })
    };
    match result {
        Ok(()) => Ok(()),
        Err(err) if force && err.code() == FsErrorCode::NotFound => Ok(()),
        Err(err) => Err(throw_fs_error(&ctx, err)),
    }
}

fn host_fs_unlink_sync(ctx: Ctx<'_>, path: String) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        let text = resolved.to_string_lossy().into_owned();
        let info = lstat(&text).map_err(|e| throw_fs_error(&ctx, e))?;
        if info.is_directory {
            return Err(throw_with_code(
                &ctx,
                None,
                Some("EISDIR"),
                "illegal operation on a directory, unlink",
            ));
        }
        return remove(text, RemoveOptions { recursive: false })
            .map_err(|e| throw_fs_error(&ctx, e));
    }
    if stat_checked_nofollow(&resolved, false)
        .map(|info| info.is_directory)
        .unwrap_or(false)
    {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("EISDIR"),
            "illegal operation on a directory, unlink",
        ));
    }
    unlink_checked_nofollow(&resolved).map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_rename_sync(ctx: Ctx<'_>, old_path: String, new_path: String) -> Result<()> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &old_path,
        true,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &old_path,
        true,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &new_path,
        true,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &new_path,
        true,
    )?;
    lite_move_prewalk(&ctx, &src_resolved, &dest_resolved)?;
    lite_ensure_directory_rename_atomic(&ctx, &src_resolved)?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        rename(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
        )
        .map_err(|e| throw_fs_error(&ctx, e))
    } else {
        rename_checked_nofollow(&src_resolved, &dest_resolved).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_copy_file_sync(ctx: Ctx<'_>, src: String, dest: String, overwrite: bool) -> Result<()> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &src,
        false,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    if overwrite {
        lite_fs_check(
            &ctx,
            vaeljs_module_policy::permissions::FsVerb::Remove,
            &dest,
            false,
        )?;
    }
    if crate::perm_state::snapshot(&ctx).fast_path {
        copy_file(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
            CopyOptions { overwrite },
        )
        .map_err(|e| throw_fs_error(&ctx, e))
    } else {
        copy_file_checked_nofollow(&src_resolved, &dest_resolved, CopyOptions { overwrite })
            .map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_realpath_sync(ctx: Ctx<'_>, path: String) -> Result<String> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    realpath(path)
        .map_err(|e| throw_fs_error(&ctx, e))
        .and_then(|p| path_to_string(&ctx, p))
}

fn host_fs_mkdtemp_sync(ctx: Ctx<'_>, prefix: String) -> Result<String> {
    let prefix = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &prefix,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    if crate::perm_state::snapshot(&ctx).fast_path {
        mkdtemp(&prefix)
    } else {
        mkdtemp_checked(&prefix)
    }
    .map_err(|e| throw_core_error(&ctx, e))
    .and_then(|p| path_to_string(&ctx, p))
}

fn mkstemp_result_to_js<'js>(
    ctx: &Ctx<'js>,
    res: std::result::Result<(u32, std::path::PathBuf), vaeljs_node_core::error::NodeCoreError>,
) -> Result<Object<'js>> {
    let (fd, path) = res.map_err(|e| throw_core_error(ctx, e))?;
    // On path conversion failure, close the registered descriptor and
    // remove the created file so neither leaks (SEC-R2-8).
    let path_str = match path_to_string(ctx, path.clone()) {
        Ok(s) => s,
        Err(err) => {
            if let Some(state) = ctx.userdata::<NodeCompatState>() {
                let _ = state.fd_table.close(fd);
            }
            let _ = std::fs::remove_file(&path);
            return Err(err);
        }
    };
    let obj = Object::new(ctx.clone())?;
    obj.set_prototype(None)?;
    obj.set("fd", fd)?;
    obj.set("path", path_str)?;
    Ok(obj)
}

fn host_fs_mkstemp_sync<'js>(ctx: Ctx<'js>, prefix: String) -> Result<Object<'js>> {
    let prefix = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &prefix,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let res = if state.permission_fast_path {
        mkstemp(&prefix, &state.fd_table)
    } else {
        mkstemp_checked(&prefix, &state.fd_table)
    };
    mkstemp_result_to_js(&ctx, res)
}

fn host_fs_open_constants<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set_prototype(None)?;
    for (name, value) in open_flag_constants() {
        obj.set(name, value)?;
    }
    Ok(obj)
}

fn parse_open_args<'js>(
    ctx: &Ctx<'js>,
    flags: Value<'js>,
    mode: Opt<Value<'js>>,
) -> Result<(u32, u32)> {
    let flag_bits = if let Some(s) = flags.as_string() {
        parse_open_flags(&s.to_string()?).map_err(|e| throw_fs_error(ctx, e))?
    } else if let Some(n) = flags.as_number() {
        let val = parse_non_neg_u64(ctx, n, "flags")?;
        u32::try_from(val).map_err(|_| {
            throw_with_code(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                "flags out of range",
            )
        })?
    } else {
        return Err(Exception::throw_type(
            ctx,
            "flags must be a string or integer",
        ));
    };

    let mode_bits = match mode.0 {
        None => 0o666,
        Some(v) if v.is_undefined() || v.is_null() => 0o666,
        Some(v) => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, "mode must be a number"))?;
            let val = parse_non_neg_u64(ctx, num, "mode")?;
            u32::try_from(val).map_err(|_| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "mode out of range",
                )
            })?
        }
    };

    Ok((flag_bits, mode_bits))
}

fn host_fs_open_sync<'js>(
    ctx: Ctx<'js>,
    path: String,
    flags: Value<'js>,
    mode: Opt<Value<'js>>,
) -> Result<u32> {
    let (flag_bits, mode_bits) = parse_open_args(&ctx, flags, mode)?;
    let flag_value = |name: &str| {
        open_flag_constants()
            .into_iter()
            .find(|(n, _)| n == &name)
            .map_or(0, |(_, v)| v)
    };
    let accmode = flag_bits & 3;
    let readable = accmode == 0 || accmode == 2;
    let writable = accmode == 1
        || accmode == 2
        || (flag_bits & flag_value("O_CREAT")) != 0
        || (flag_bits & flag_value("O_TRUNC")) != 0
        || (flag_bits & flag_value("O_APPEND")) != 0;
    use vaeljs_module_policy::permissions::FsVerb;
    let resolved = if readable && !writable {
        lite_fs_check(&ctx, FsVerb::Read, &path, false)?
    } else if writable && !readable {
        lite_fs_check(&ctx, FsVerb::Write, &path, false)?
    } else {
        lite_fs_check(&ctx, FsVerb::Read, &path, false)?;
        lite_fs_check(&ctx, FsVerb::Write, &path, false)?
    };
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        state
            .fd_table
            .open(resolved, flag_bits, mode_bits)
            .map_err(|e| throw_fs_error(&ctx, e))
    } else {
        state
            .fd_table
            .open_checked_nofollow(resolved, flag_bits, mode_bits)
            .map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_read_sync<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    target_view: Value<'js>,
    position: Opt<Value<'js>>,
) -> Result<usize> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let pos = match position.0 {
        Some(v) => parse_opt_non_neg_u64(&ctx, v, "position")?,
        None => None,
    };
    with_uint8_array_bytes_mut(&ctx, &target_view, "expected Uint8Array", |slice| {
        validate_read_position(&ctx, pos, slice.len())?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        lite_check_fd(&ctx, &state.fd_table, fd, "read")?;
        state
            .fd_table
            .read(fd, slice, pos)
            .map_err(|e| throw_fs_error(&ctx, e))
    })
}

fn host_fs_write_sync<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    data: Value<'js>,
    position: Opt<Value<'js>>,
) -> Result<usize> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let pos = match position.0 {
        Some(v) => parse_opt_non_neg_u64(&ctx, v, "position")?,
        None => None,
    };
    with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        lite_check_fd(&ctx, &state.fd_table, fd, "write")?;
        state
            .fd_table
            .write(fd, slice, pos)
            .map_err(|e| throw_fs_error(&ctx, e))
    })
}

fn host_fs_close_sync(ctx: Ctx<'_>, fd: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .fd_table
        .close(fd)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_fstat_sync<'js>(ctx: Ctx<'js>, fd: f64) -> Result<Object<'js>> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let info = {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        lite_check_fd(&ctx, &state.fd_table, fd, "stat")?;
        state
            .fd_table
            .fstat(fd)
            .map_err(|e| throw_fs_error(&ctx, e))?
    };
    stat_to_js(&ctx, info)
}

fn host_fs_fsync_sync(ctx: Ctx<'_>, fd: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .fd_table
        .fsync(fd)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_ftruncate_sync(ctx: Ctx<'_>, fd: f64, len: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let len = parse_non_neg_u64(&ctx, len, "len")?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    lite_check_fd(&ctx, &state.fd_table, fd, "truncate")?;
    state
        .fd_table
        .ftruncate(fd, len)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_truncate_sync(ctx: Ctx<'_>, path: String, len: f64) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &resolved.to_string_lossy(),
        false,
    )?;

    let len = parse_non_neg_u64(&ctx, len, "len")?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        truncate(resolved.to_string_lossy().into_owned(), len).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        truncate_checked_nofollow(&resolved, len).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_access_sync(ctx: Ctx<'_>, path: String, mode: f64) -> Result<()> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    let raw = parse_non_neg_u64(&ctx, mode, "mode")?;
    let mode_u32 = u32::try_from(raw).map_err(|_| {
        throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "mode out of range",
        )
    })?;
    access(path, mode_u32).map_err(|e| throw_fs_error(&ctx, e))
}

fn parse_symlink_kind(ctx: &Ctx<'_>, kind: Opt<Option<String>>) -> Result<SymlinkKind> {
    match kind.0.flatten().as_deref() {
        None | Some("file") => Ok(SymlinkKind::File),
        Some("dir") => Ok(SymlinkKind::Dir),
        Some("junction") => Ok(SymlinkKind::Junction),
        Some(_) => Err(throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_FS_INVALID_SYMLINK_TYPE"),
            "symlink type must be 'file', 'dir', or 'junction'",
        )),
    }
}

fn host_fs_symlink_sync(
    ctx: Ctx<'_>,
    target: String,
    path: String,
    kind: Opt<Option<String>>,
) -> Result<()> {
    let snap = crate::perm_state::snapshot(&ctx);
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Link,
        &path,
        false,
    )?;
    lite_symlink_target_check(&ctx, &snap, &target, &dest_resolved)?;
    let symlink_kind = parse_symlink_kind(&ctx, kind)?;
    if snap.fast_path {
        symlink(
            target,
            dest_resolved.to_string_lossy().into_owned(),
            symlink_kind,
        )
    } else {
        symlink_checked_nofollow(
            std::path::Path::new(&target),
            &dest_resolved,
            Some(symlink_kind),
        )
    }
    .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_readlink_sync(ctx: Ctx<'_>, path: String) -> Result<String> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        true,
    )?
    .to_string_lossy()
    .into_owned();

    readlink(path).map_err(|e| throw_fs_error(&ctx, e))
}

fn parse_mode_u32(ctx: &Ctx<'_>, mode: f64) -> Result<u32> {
    let raw = parse_non_neg_u64(ctx, mode, "mode")?;
    u32::try_from(raw).map_err(|_| {
        throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "mode out of range",
        )
    })
}

fn parse_owner_id<'js>(ctx: &Ctx<'js>, value: Opt<Value<'js>>, name: &str) -> Result<Option<u32>> {
    match value.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => parse_opt_non_neg_u64(ctx, v, name)?
            .map(|n| {
                u32::try_from(n).map_err(|_| {
                    throw_with_code(
                        ctx,
                        Some("RangeError"),
                        Some("ERR_OUT_OF_RANGE"),
                        "id out of range",
                    )
                })
            })
            .transpose(),
    }
}

fn host_fs_chmod_sync(ctx: Ctx<'_>, path: String, mode: f64) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let mode_u32 = parse_mode_u32(&ctx, mode)?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        chmod(resolved, mode_u32).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        chmod_checked_nofollow(&resolved, mode_u32, true).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn parse_cp_options<'js>(opts_obj: &Object<'js>) -> Result<CpOptions> {
    Ok(CpOptions {
        recursive: opts_obj.get("recursive")?,
        force: opts_obj.get("force")?,
        error_on_exist: opts_obj.get("errorOnExist")?,
        dereference: opts_obj.get("dereference")?,
        verbatim_symlinks: opts_obj.get("verbatimSymlinks")?,
        preserve_timestamps: opts_obj.get("preserveTimestamps")?,
    })
}

fn host_fs_cp_sync<'js>(
    ctx: Ctx<'js>,
    src: String,
    dest: String,
    opts_obj: Object<'js>,
) -> Result<()> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &src,
        false,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    lite_cp_prewalk(&ctx, &src_resolved, &dest_resolved)?;
    let cp_opts = parse_cp_options(&opts_obj)?;
    // Checked single-file copies use the pinned copy; directory trees
    // keep the std `cp` walker (dirfd-pinned per level on Unix) for
    // Node's merge/dereference semantics.
    let is_file = stat_checked_nofollow(&src_resolved, false)
        .map(|info| info.is_file)
        .unwrap_or(false);
    if !crate::perm_state::snapshot(&ctx).fast_path && is_file && !cp_opts.dereference {
        return copy_file_checked_nofollow(
            &src_resolved,
            &dest_resolved,
            CopyOptions {
                overwrite: cp_opts.force,
            },
        )
        .map_err(|e| throw_fs_error(&ctx, e));
    }
    cp(
        src_resolved.to_string_lossy().into_owned(),
        dest_resolved.to_string_lossy().into_owned(),
        &cp_opts,
    )
    .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_link_sync(ctx: Ctx<'_>, existing_path: String, new_path: String) -> Result<()> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &existing_path,
        false,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Link,
        &existing_path,
        false,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Link,
        &new_path,
        false,
    )?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        link(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
        )
    } else {
        link_checked_nofollow(&src_resolved, &dest_resolved)
    }
    .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_chown_sync<'js>(
    ctx: Ctx<'js>,
    path: String,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let uid = parse_owner_id(&ctx, uid, "uid")?;
    let gid = parse_owner_id(&ctx, gid, "gid")?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        chown(resolved, uid, gid).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        chown_checked_nofollow(&resolved, uid, gid, true).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_lchown_sync<'js>(
    ctx: Ctx<'js>,
    path: String,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    let uid = parse_owner_id(&ctx, uid, "uid")?;
    let gid = parse_owner_id(&ctx, gid, "gid")?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        lchown(resolved, uid, gid).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        chown_checked_nofollow(&resolved, uid, gid, false).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_lchmod_sync(ctx: Ctx<'_>, path: String, mode: f64) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    let mode_u32 = parse_mode_u32(&ctx, mode)?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        lchmod(resolved, mode_u32).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        chmod_checked_nofollow(&resolved, mode_u32, false).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_lutimes_sync(ctx: Ctx<'_>, path: String, atime: f64, mtime: f64) -> Result<()> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    if crate::perm_state::snapshot(&ctx).fast_path {
        lutimes(resolved, atime, mtime).map_err(|e| throw_fs_error(&ctx, e))
    } else {
        utimes_checked_nofollow(&resolved, atime, mtime, false).map_err(|e| throw_fs_error(&ctx, e))
    }
}

fn host_fs_statfs_sync<'js>(ctx: Ctx<'js>, path: String) -> Result<Object<'js>> {
    let path = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();

    let info = statfs(path).map_err(|e| throw_fs_error(&ctx, e))?;
    statfs_to_js(&ctx, info)
}

fn host_fs_fdatasync_sync(ctx: Ctx<'_>, fd: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .fd_table
        .fdatasync(fd)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_fchmod_sync(ctx: Ctx<'_>, fd: f64, mode: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let mode_u32 = parse_mode_u32(&ctx, mode)?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    lite_check_fd(&ctx, &state.fd_table, fd, "metadata")?;
    state
        .fd_table
        .fchmod(fd, mode_u32)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_fchown_sync<'js>(
    ctx: Ctx<'js>,
    fd: f64,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let uid = parse_owner_id(&ctx, uid, "uid")?;
    let gid = parse_owner_id(&ctx, gid, "gid")?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    lite_check_fd(&ctx, &state.fd_table, fd, "metadata")?;
    state
        .fd_table
        .fchown(fd, uid, gid)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn host_fs_futimes_sync(ctx: Ctx<'_>, fd: f64, atime: f64, mtime: f64) -> Result<()> {
    let fd = parse_fd_arg(&ctx, fd)?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    lite_check_fd(&ctx, &state.fd_table, fd, "metadata")?;
    state
        .fd_table
        .futimes(fd, atime, mtime)
        .map_err(|e| throw_fs_error(&ctx, e))
}

fn read_stdio_mode<'js>(ctx: &Ctx<'js>, opts_obj: &Object<'js>, key: &str) -> Result<StdioMode> {
    let val: Value<'js> = opts_obj.get(key)?;
    if val.is_undefined() || val.is_null() {
        return Ok(StdioMode::Pipe);
    }
    let Some(text) = val.as_string() else {
        return Err(Exception::throw_type(ctx, "stdio mode must be a string"));
    };
    let mode = text.to_string()?;
    StdioMode::parse(&mode).ok_or_else(|| Exception::throw_type(ctx, "unsupported stdio mode"))
}

fn parse_spawn_options<'js>(
    ctx: &Ctx<'js>,
    args: Array<'js>,
    opts_obj: Object<'js>,
) -> Result<(Vec<String>, SpawnOptions)> {
    let args_vec = read_string_vec(ctx, args)?;
    let mut spawn_opts = SpawnOptions::default();

    let cwd_val: Value<'js> = opts_obj.get("cwd")?;
    if !cwd_val.is_undefined() && !cwd_val.is_null() {
        let Some(s) = cwd_val.as_string() else {
            return Err(Exception::throw_type(ctx, "cwd must be a string"));
        };
        spawn_opts.cwd = Some(PathBuf::from(s.to_string()?));
    }

    let env_val: Value<'js> = opts_obj.get("env")?;
    if !env_val.is_undefined() && !env_val.is_null() {
        let Some(env_arr) = env_val.into_array() else {
            return Err(Exception::throw_type(ctx, "env must be an array"));
        };
        let count = array_length(ctx, &env_arr)?;
        if count > MAX_CHILD_ENV {
            return Err(Exception::throw_range(
                ctx,
                &format!("env length exceeds maximum ({MAX_CHILD_ENV})"),
            ));
        }
        let mut pairs = Vec::new();
        pairs
            .try_reserve_exact(count)
            .map_err(|_| Exception::throw_range(ctx, "env allocation failed"))?;
        for idx in 0..count {
            let index = u32::try_from(idx)
                .map_err(|_| Exception::throw_range(ctx, "env index out of range"))?;
            let entry = own_array_element(
                ctx,
                &env_arr,
                index,
                "env entries must be plain data properties",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "env entries must be [key, value] pairs"))?;
            let Some(pair) = entry.into_array() else {
                return Err(Exception::throw_type(
                    ctx,
                    "env entries must be [key, value] pairs",
                ));
            };
            let k_val =
                own_array_element(ctx, &pair, 0, "env entry key must be a plain data property")?
                    .ok_or_else(|| Exception::throw_type(ctx, "env entry key must be a string"))?;
            let v_val = own_array_element(
                ctx,
                &pair,
                1,
                "env entry value must be a plain data property",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "env entry value must be a string"))?;
            let (Some(k), Some(v)) = (k_val.as_string(), v_val.as_string()) else {
                return Err(Exception::throw_type(
                    ctx,
                    "env entries must be [string, string] pairs",
                ));
            };
            pairs.push((k.to_string()?, v.to_string()?));
        }
        spawn_opts.clear_env = true;
        spawn_opts.env = Some(pairs);
    }

    let clear_val: Value<'js> = opts_obj.get("clearEnv")?;
    if let Some(flag) = clear_val.as_bool()
        && flag
    {
        spawn_opts.clear_env = true;
    }
    spawn_opts.stdin_mode = read_stdio_mode(ctx, &opts_obj, "stdinMode")?;
    spawn_opts.stdout_mode = read_stdio_mode(ctx, &opts_obj, "stdoutMode")?;
    spawn_opts.stderr_mode = read_stdio_mode(ctx, &opts_obj, "stderrMode")?;

    let input_val: Value<'js> = opts_obj.get("input")?;
    if !input_val.is_undefined() && !input_val.is_null() {
        spawn_opts.stdin = Some(read_bytes(ctx, &input_val, "input must be a Uint8Array")?);
    }

    let timeout_val: Value<'js> = opts_obj.get("timeoutMs")?;
    if !timeout_val.is_undefined() && !timeout_val.is_null() {
        let Some(ms) = timeout_val.as_number() else {
            return Err(Exception::throw_type(ctx, "timeout must be a number"));
        };
        // NCP-15: timeout 0 means no timeout.
        if ms > 0.0 {
            spawn_opts.timeout_ms = Some(ms as u64);
        }
    }

    // NCP-01/R3-L1: forward privilege-drop/identity options, never drop
    // them, and never saturating-truncate: only finite integers in
    // `0..=u32::MAX` may become a `uid`/`gid` (4294967296 must NOT wrap
    // to root 0, 1.5 must NOT truncate to 1).
    for (field, target) in [("uid", &mut spawn_opts.uid), ("gid", &mut spawn_opts.gid)] {
        let val: Value<'js> = opts_obj.get(field)?;
        if !val.is_undefined() && !val.is_null() {
            let Some(n) = val.as_number() else {
                return Err(Exception::throw_type(
                    ctx,
                    &format!("options.{field} must be a number"),
                ));
            };
            if !n.is_finite() || n < 0.0 || n > u32::MAX as f64 || n.fract() != 0.0 {
                return Err(throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    &format!(
                        "The value of \"options.{field}\" is out of range. It must be an integer in the range 0..4294967295"
                    ),
                ));
            }
            *target = Some(n as u32);
        }
    }
    // R3-L1: reject ANY non-undefined/non-null `groups` immediately,
    // WITHOUT looping 0..count (a fake `{length: 1e9}` must not spin):
    // non-arrays fail type validation; arrays throw ERR_UNSUPPORTED
    // because supplementary groups cannot be applied (never silently
    // inherit the parent's groups).
    let groups_val: Value<'js> = opts_obj.get("groups")?;
    if !groups_val.is_undefined() && !groups_val.is_null() {
        if !groups_val.is_array() {
            return Err(throw_with_code(
                ctx,
                Some("TypeError"),
                Some("ERR_INVALID_ARG_TYPE"),
                "The \"options.groups\" property must be of type array",
            ));
        }
        return Err(throw_with_code(
            ctx,
            None,
            Some("ERR_UNSUPPORTED"),
            "options.groups is not supported in vaeljs",
        ));
    }
    let argv0_val: Value<'js> = opts_obj.get("argv0")?;
    if !argv0_val.is_undefined() && !argv0_val.is_null() {
        let Some(s) = argv0_val.as_string() else {
            return Err(Exception::throw_type(ctx, "argv0 must be a string"));
        };
        spawn_opts.argv0 = Some(s.to_string()?);
    }

    let max_buf_val: Value<'js> = opts_obj.get("maxBuffer")?;
    if !max_buf_val.is_undefined() && !max_buf_val.is_null() {
        let Some(n) = max_buf_val.as_number() else {
            return Err(Exception::throw_type(ctx, "maxBuffer must be a number"));
        };
        if !n.is_finite() || n < 0.0 || n > MAX_MAX_BUFFER as f64 {
            return Err(Exception::throw_range(
                ctx,
                &format!("options.maxBuffer must be between 0 and {MAX_MAX_BUFFER}"),
            ));
        }
        spawn_opts.max_buffer = n as usize;
    } else {
        spawn_opts.max_buffer = DEFAULT_MAX_BUFFER;
    }

    Ok((args_vec, spawn_opts))
}

fn spawn_outcome_to_js<'js>(
    ctx: &Ctx<'js>,
    outcome: std::result::Result<SpawnOutput, NodeCoreError>,
) -> Result<std::result::Result<Object<'js>, NodeCoreError>> {
    let res_obj = Object::new(ctx.clone())?;
    match outcome {
        Ok(out) => {
            // NCP-16: truncated output is ENOBUFS with `status: null`.
            match if out.truncated { None } else { out.status } {
                Some(code) => res_obj.set("status", code)?,
                None => res_obj.set("status", Value::new_null(ctx.clone()))?,
            }
            match out.signal {
                Some(sig) => res_obj.set("signal", sig)?,
                None => res_obj.set("signal", Value::new_null(ctx.clone()))?,
            }
            res_obj.set("stdout", TypedArray::<u8>::new(ctx.clone(), out.stdout)?)?;
            res_obj.set("stderr", TypedArray::<u8>::new(ctx.clone(), out.stderr)?)?;
            if out.budget_exceeded {
                // R3-H2: shared-budget exhaustion (not per-child maxBuffer).
                res_obj.set("errorCode", "ERR_CHILD_PROCESS_STDIO_MAXBUFFER")?;
                res_obj.set("errorMessage", "child stdio exceeded maximum total buffer")?;
            } else if out.truncated {
                res_obj.set("errorCode", "ENOBUFS")?;
                res_obj.set("errorMessage", "child stdio exceeded maxBuffer")?;
            } else if out.timed_out {
                res_obj.set("errorCode", "ETIMEDOUT")?;
                res_obj.set("errorMessage", "Command timed out")?;
            } else {
                res_obj.set("errorCode", Value::new_null(ctx.clone()))?;
                res_obj.set("errorMessage", Value::new_null(ctx.clone()))?;
            }
            res_obj.set("timedOut", out.timed_out)?;
            res_obj.set("truncated", out.truncated)?;
            res_obj.set("pid", out.pid)?;
            Ok(Ok(res_obj))
        }
        Err(err)
            if matches!(
                err.code(),
                NodeCoreErrorCode::NotFound
                    | NodeCoreErrorCode::PermissionDenied
                    | NodeCoreErrorCode::Io
                    | NodeCoreErrorCode::ProcessError
            ) =>
        {
            res_obj.set("status", Value::new_null(ctx.clone()))?;
            res_obj.set("signal", Value::new_null(ctx.clone()))?;
            res_obj.set("stdout", TypedArray::<u8>::new(ctx.clone(), Vec::new())?)?;
            res_obj.set("stderr", TypedArray::<u8>::new(ctx.clone(), Vec::new())?)?;
            res_obj.set("errorCode", node_error_code_str(&err))?;
            res_obj.set("errorMessage", err.to_string())?;
            res_obj.set("timedOut", false)?;
            res_obj.set("truncated", false)?;
            res_obj.set("pid", 0u32)?;
            Ok(Ok(res_obj))
        }
        Err(err) => Ok(Err(err)),
    }
}

fn host_child_spawn_sync<'js>(
    ctx: Ctx<'js>,
    command: String,
    args: Array<'js>,
    opts_obj: Object<'js>,
) -> Result<Object<'js>> {
    let (args_vec, spawn_opts) = parse_spawn_options(&ctx, args, opts_obj)?;
    let outcome = spawn_sync(&command, &args_vec, &spawn_opts);
    match spawn_outcome_to_js(&ctx, outcome)? {
        Ok(obj) => Ok(obj),
        Err(err) => Err(throw_core_error(&ctx, err)),
    }
}

fn throw_cipher_error(ctx: &Ctx<'_>, err: CipherError) -> rquickjs::Error {
    // Node-surface cipher failures use Node's `ERR_*` codes (the
    // `VAEL_CRYPTO_*` spellings remain on the `vael:crypto` surface).
    let (kind, code): (Option<&str>, Option<&str>) = match err.code() {
        CipherErrorCode::Algorithm => (None, Some("ERR_CRYPTO_UNKNOWN_CIPHER")),
        CipherErrorCode::Key => (None, Some("ERR_CRYPTO_INVALID_KEYLEN")),
        CipherErrorCode::Iv => (None, Some("ERR_CRYPTO_INVALID_IV")),
        CipherErrorCode::Tag | CipherErrorCode::MissingTag => {
            (None, Some("ERR_CRYPTO_INVALID_AUTH_TAG"))
        }
        CipherErrorCode::Authentication => (None, None),
        CipherErrorCode::Padding => (None, Some("ERR_OSSL_BAD_DECRYPT")),
        CipherErrorCode::State | CipherErrorCode::Closed | CipherErrorCode::Unsupported => {
            (None, Some("ERR_CRYPTO_INVALID_STATE"))
        }
        CipherErrorCode::Limit => (Some("RangeError"), Some("ERR_OUT_OF_RANGE")),
        CipherErrorCode::TooManyObjects => {
            (Some("RangeError"), Some("ERR_CRYPTO_TOO_MANY_OBJECTS"))
        }
        CipherErrorCode::Busy => (Some("RangeError"), Some("ERR_CRYPTO_BUSY")),
        _ => (None, Some(err.code().as_str())),
    };
    let message = if err.code() == CipherErrorCode::Authentication {
        "Unsupported state or unable to authenticate data"
    } else {
        err.message()
    };
    throw_with_code(ctx, kind, code, message)
}

fn throw_scrypt_error(ctx: &Ctx<'_>, err: ScryptError) -> rquickjs::Error {
    let kind = match err.code() {
        ScryptErrorCode::Limit | ScryptErrorCode::Range => Some("RangeError"),
        _ => None,
    };
    let code = match err.code() {
        ScryptErrorCode::Range => Some("ERR_OUT_OF_RANGE"),
        _ => err.code().as_str(),
    };
    throw_with_code(ctx, kind, code, err.message())
}

fn throw_hkdf_error(ctx: &Ctx<'_>, err: HkdfError) -> rquickjs::Error {
    let kind = match err.code() {
        HkdfErrorCode::Limit | HkdfErrorCode::Range => Some("RangeError"),
        _ => None,
    };
    let code = match err.code() {
        HkdfErrorCode::Range => Some("ERR_OUT_OF_RANGE"),
        _ => err.code().as_str(),
    };
    throw_with_code(ctx, kind, code, err.message())
}

fn host_crypto_random_bytes<'js>(ctx: Ctx<'js>, size: usize) -> Result<TypedArray<'js, u8>> {
    let bytes = random_bytes(size).map_err(|err| {
        let kind = match err.code() {
            EnvelopeErrorCode::Limit => Some("RangeError"),
            _ => None,
        };
        throw_with_code(&ctx, kind, Some(err.code().as_str()), &err.to_string())
    })?;
    TypedArray::<u8>::new(ctx, bytes)
}

fn host_crypto_asymmetric<'js>(
    ctx: Ctx<'js>,
    operation: String,
    options: String,
    key: Value<'js>,
    data: Value<'js>,
    extra: Value<'js>,
) -> Result<TypedArray<'js, u8>> {
    use vaeljs_node_core::crypto_asymmetric::run;
    asymmetric_input_size(&ctx, &operation, &options, &key, &data, &extra)?;
    let key = copy_asymmetric_input(&ctx, &key)?;
    let data = copy_asymmetric_input(&ctx, &data)?;
    let extra = copy_asymmetric_input(&ctx, &extra)?;
    let output = run(&operation, &options, &key, &data, &extra)
        .map_err(|err| throw_asymmetric_error(&ctx, err))?;
    TypedArray::<u8>::new_copy(ctx, &output)
}

fn throw_asymmetric_error(
    ctx: &Ctx<'_>,
    err: vaeljs_node_core::crypto_asymmetric::AsymmetricError,
) -> rquickjs::Error {
    throw_with_code(ctx, None, Some(err.code()), &err.to_string())
}

const ASYMMETRIC_BYTES_TYPE: &str = "asymmetric input must be a Uint8Array";

fn asymmetric_input_size<'js>(
    ctx: &Ctx<'js>,
    operation: &str,
    options: &str,
    key: &Value<'js>,
    data: &Value<'js>,
    extra: &Value<'js>,
) -> Result<usize> {
    use vaeljs_node_core::crypto_asymmetric::validate_input_sizes;
    let size =
        |value| {
            with_uint8_array_bytes_non_shared(ctx, value, ASYMMETRIC_BYTES_TYPE, |bytes| {
                Ok(bytes.len())
            })
        };
    let (key, data, extra) = (size(key)?, size(data)?, size(extra)?);
    validate_input_sizes(operation, options.len(), key, data, extra)
        .map_err(|err| throw_asymmetric_error(ctx, err))?;
    Ok(key + data + extra)
}

fn copy_asymmetric_input<'js>(ctx: &Ctx<'js>, input: &Value<'js>) -> Result<Zeroizing<Vec<u8>>> {
    with_uint8_array_bytes_non_shared(ctx, input, ASYMMETRIC_BYTES_TYPE, |bytes| {
        Ok(Zeroizing::new(bytes.to_vec()))
    })
}

fn host_crypto_random_uuid(ctx: Ctx<'_>) -> Result<String> {
    random_uuid().map_err(|e| throw_core_error(&ctx, e))
}

fn host_crypto_random_int(ctx: Ctx<'_>, min: f64, max: f64) -> Result<f64> {
    let min_i = parse_safe_i64(&ctx, min, "min")?;
    let max_i = parse_safe_i64(&ctx, max, "max")?;
    let val = random_int(min_i, max_i).map_err(|err| {
        let kind = match err.code() {
            EnvelopeErrorCode::Limit => Some("RangeError"),
            _ => None,
        };
        throw_with_code(&ctx, kind, Some(err.code().as_str()), &err.to_string())
    })?;
    Ok(val as f64)
}

fn throw_digest_error(
    ctx: &Ctx<'_>,
    err: vaeljs_node_core::crypto::hash::HashError,
) -> rquickjs::Error {
    let (kind, code) = match err.code() {
        HashErrorCode::TooManyObjects => (Some("RangeError"), Some("ERR_CRYPTO_TOO_MANY_OBJECTS")),
        HashErrorCode::Limit => (Some("RangeError"), Some(err.code().as_str())),
        _ => (None, Some(err.code().as_str())),
    };
    throw_with_code(ctx, kind, code, err.message())
}

fn host_crypto_hash_create(ctx: Ctx<'_>, algorithm: String) -> Result<u32> {
    let alg = HashAlgorithm::parse(&algorithm).ok_or_else(|| {
        throw_with_code(
            &ctx,
            None,
            Some("ERR_CRYPTO_HASH_UNKNOWN"),
            "Digest method not supported",
        )
    })?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.digest_table.borrow_mut();
    table
        .create_hash(alg)
        .map_err(|e| throw_digest_error(&ctx, e))
}

fn host_crypto_hmac_create<'js>(ctx: Ctx<'js>, algorithm: String, key: Value<'js>) -> Result<u32> {
    let alg = HmacAlgorithm::parse(&algorithm).ok_or_else(|| {
        throw_with_code(
            &ctx,
            None,
            Some("ERR_CRYPTO_HASH_UNKNOWN"),
            "Digest method not supported",
        )
    })?;
    let key_bytes = Zeroizing::new(read_bytes(&ctx, &key, "key must be a Uint8Array")?);
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.digest_table.borrow_mut();
    table
        .create_hmac(alg, &key_bytes)
        .map_err(|e| throw_digest_error(&ctx, e))
}

fn host_crypto_hash_update<'js>(ctx: Ctx<'js>, handle: u32, data: Value<'js>) -> Result<()> {
    let bytes = read_bytes(&ctx, &data, "data must be a Uint8Array")?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.digest_table.borrow_mut();
    table
        .update(handle, &bytes)
        .map_err(|e| throw_with_code(&ctx, None, Some(e.code().as_str()), e.message()))
}

fn host_crypto_hash_digest<'js>(ctx: Ctx<'js>, handle: u32) -> Result<TypedArray<'js, u8>> {
    let bytes = {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut table = state.digest_table.borrow_mut();
        table
            .digest(handle, OutputEncoding::Binary)
            .map_err(|e| throw_with_code(&ctx, None, Some(e.code().as_str()), e.message()))?
    };
    TypedArray::<u8>::new(ctx, bytes)
}

fn host_crypto_hash_close(ctx: Ctx<'_>, handle: u32) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.digest_table.borrow_mut().close(handle);
    Ok(())
}

fn host_crypto_hash_clone<'js>(ctx: Ctx<'js>, handle: u32) -> Result<u32> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .digest_table
        .borrow_mut()
        .clone_handle(handle)
        .map_err(|e| throw_digest_error(&ctx, e))
}

fn host_crypto_pbkdf2_sync<'js>(
    ctx: Ctx<'js>,
    password: Value<'js>,
    salt: Value<'js>,
    iterations: u32,
    keylen: usize,
    digest: String,
) -> Result<TypedArray<'js, u8>> {
    let alg = HashAlgorithm::parse(&digest).ok_or_else(|| {
        throw_with_code(
            &ctx,
            Some("TypeError"),
            Some("ERR_CRYPTO_INVALID_DIGEST"),
            "Invalid digest",
        )
    })?;
    let pw_bytes = Zeroizing::new(read_bytes(
        &ctx,
        &password,
        "password must be a Uint8Array",
    )?);
    let salt_bytes = Zeroizing::new(read_bytes(&ctx, &salt, "salt must be a Uint8Array")?);
    if keylen == 0 {
        return TypedArray::<u8>::new(ctx, Vec::new());
    }
    let out = Zeroizing::new(
        core_pbkdf2_zeroizing(alg, &pw_bytes, &salt_bytes, iterations, keylen).map_err(|e| {
            let (kind, code) = match e.code() {
                vaeljs_node_core::crypto::password::PasswordErrorCode::Range => {
                    (Some("RangeError"), Some("ERR_OUT_OF_RANGE"))
                }
                _ => (None, e.code().as_str()),
            };
            throw_with_code(&ctx, kind, code, e.message())
        })?,
    );
    TypedArray::<u8>::new_copy(ctx, &out)
}

fn host_crypto_scrypt_sync<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 6 || args.0.len() > 7 {
        return Err(Exception::throw_type(
            &ctx,
            "cryptoScryptSync expects 6 or 7 arguments",
        ));
    }
    let pw_bytes = Zeroizing::new(read_bytes(
        &ctx,
        &args.0[0],
        "password must be a Uint8Array",
    )?);
    let salt_bytes = Zeroizing::new(read_bytes(&ctx, &args.0[1], "salt must be a Uint8Array")?);
    let keylen_num = args.0[2]
        .as_number()
        .ok_or_else(|| Exception::throw_type(&ctx, "keylen must be a number"))?;
    let keylen_u64 = parse_non_neg_u64(&ctx, keylen_num, "keylen")?;
    let keylen_usize = usize::try_from(keylen_u64).unwrap_or(usize::MAX);
    let parse_u32_arg = |val: &Value<'js>, name: &str| -> Result<u32> {
        let num = val
            .as_number()
            .ok_or_else(|| Exception::throw_type(&ctx, &format!("{name} must be a number")))?;
        let raw = parse_non_neg_u64(&ctx, num, name)?;
        Ok(u32::try_from(raw).unwrap_or(u32::MAX))
    };
    let log_n = parse_u32_arg(&args.0[3], "logN")?;
    let r = parse_u32_arg(&args.0[4], "r")?;
    let p = parse_u32_arg(&args.0[5], "p")?;
    let maxmem_opt = match args.0.get(6) {
        Some(v) => parse_opt_non_neg_u64(&ctx, v.clone(), "maxmem")?
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        None => None,
    };
    let log_n_u8 = u8::try_from(log_n).unwrap_or(u8::MAX);
    let out = Zeroizing::new(
        core_scrypt_derive(
            &pw_bytes,
            &salt_bytes,
            keylen_usize,
            log_n_u8,
            r,
            p,
            maxmem_opt,
        )
        .map_err(|e| throw_scrypt_error(&ctx, e))?,
    );
    TypedArray::<u8>::new_copy(ctx, &out)
}

fn host_crypto_hkdf_sync<'js>(
    ctx: Ctx<'js>,
    digest: String,
    ikm: Value<'js>,
    salt: Value<'js>,
    info: Value<'js>,
    keylen: f64,
) -> Result<TypedArray<'js, u8>> {
    let alg = HashAlgorithm::parse(&digest).ok_or_else(|| {
        throw_with_code(
            &ctx,
            Some("TypeError"),
            Some("ERR_CRYPTO_INVALID_DIGEST"),
            "Invalid digest",
        )
    })?;
    let keylen_u64 = parse_non_neg_u64(&ctx, keylen, "keylen")?;
    let keylen_usize = usize::try_from(keylen_u64).unwrap_or(usize::MAX);
    let ikm_bytes = Zeroizing::new(read_bytes(&ctx, &ikm, "ikm must be a Uint8Array")?);
    let salt_bytes = Zeroizing::new(read_bytes(&ctx, &salt, "salt must be a Uint8Array")?);
    let info_bytes = Zeroizing::new(read_bytes(&ctx, &info, "info must be a Uint8Array")?);
    let out = Zeroizing::new(
        core_hkdf(alg, &ikm_bytes, &salt_bytes, &info_bytes, keylen_usize)
            .map_err(|e| throw_hkdf_error(&ctx, e))?,
    );
    TypedArray::<u8>::new_copy(ctx, &out)
}

fn host_crypto_timing_safe_equal<'js>(ctx: Ctx<'js>, a: Value<'js>, b: Value<'js>) -> Result<bool> {
    let a_bytes = read_bytes(&ctx, &a, "a must be a Uint8Array")?;
    let b_bytes = read_bytes(&ctx, &b, "b must be a Uint8Array")?;
    timing_safe_equal(&a_bytes, &b_bytes).map_err(|e| {
        throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH"),
            &e.to_string(),
        )
    })
}

fn parse_ccm_plaintext_length<'js>(ctx: &Ctx<'js>, value: &Opt<Value<'js>>) -> Result<Option<u64>> {
    match &value.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let num = v.as_number().ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("TypeError"),
                    Some("ERR_INVALID_ARG_VALUE"),
                    "The property 'options.plaintextLength' is invalid",
                )
            })?;
            if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num >= 18446744073709551616.0
            {
                return Err(throw_with_code(
                    ctx,
                    Some("TypeError"),
                    Some("ERR_INVALID_ARG_VALUE"),
                    "The property 'options.plaintextLength' is invalid",
                ));
            }
            Ok(Some(num as u64))
        }
    }
}

fn host_crypto_cipher_create<'js>(
    ctx: Ctx<'js>,
    is_encrypt: bool,
    algorithm: String,
    key: Value<'js>,
    iv: Value<'js>,
    padding: bool,
    auth_tag_length: u32,
) -> Result<u32> {
    let alg = SymmetricAlgorithm::parse(&algorithm)
        .ok_or_else(|| throw_cipher_error(&ctx, CipherError::new(CipherErrorCode::Algorithm)))?;
    let direction = if is_encrypt {
        CipherDirection::Encrypt
    } else {
        CipherDirection::Decrypt
    };
    let key_bytes = Zeroizing::new(read_bytes(&ctx, &key, "key must be a Uint8Array")?);
    let iv_bytes = Zeroizing::new(read_bytes(&ctx, &iv, "iv must be a Uint8Array")?);
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    table
        .create_symmetric_with_tag_len(
            direction,
            alg,
            &key_bytes,
            &iv_bytes,
            padding,
            auth_tag_length as usize,
        )
        .map_err(|e| throw_cipher_error(&ctx, e))
}

fn host_crypto_cipher_update<'js>(
    ctx: Ctx<'js>,
    handle: u32,
    data: Value<'js>,
) -> Result<TypedArray<'js, u8>> {
    let bytes = Zeroizing::new(read_bytes(&ctx, &data, "data must be a Uint8Array")?);
    let emitted = {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut table = state.cipher_table.borrow_mut();
        table
            .get_mut(handle)
            .map_err(|e| throw_cipher_error(&ctx, e))?
            .update(&bytes)
            .map_err(|e| throw_cipher_error(&ctx, e))?
    };
    TypedArray::<u8>::new(ctx, emitted)
}

fn host_crypto_cipher_final<'js>(ctx: Ctx<'js>, handle: u32) -> Result<Object<'js>> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    type CipherFinalPair = (Zeroizing<Vec<u8>>, Option<Zeroizing<Vec<u8>>>);
    let res: Result<CipherFinalPair> = (|| {
        let cipher = table
            .get_mut(handle)
            .map_err(|e| throw_cipher_error(&ctx, e))?;
        let data = Zeroizing::new(cipher.finalize().map_err(|e| throw_cipher_error(&ctx, e))?);
        let auth_tag = cipher.auth_tag().ok().map(Zeroizing::new);
        Ok((data, auth_tag))
    })();
    table.close(handle);
    drop(table);
    drop(state);
    let (data, auth_tag) = res?;
    let obj = Object::new(ctx.clone())?;
    // Cipher output can contain private key material; never run inherited setters.
    obj.set_prototype(None)?;
    obj.set("data", TypedArray::<u8>::new_copy(ctx.clone(), &data)?)?;
    if let Some(tag) = auth_tag {
        obj.set("authTag", TypedArray::<u8>::new_copy(ctx, &tag[..])?)?;
    } else {
        obj.set("authTag", Value::new_undefined(ctx))?;
    }
    Ok(obj)
}

fn host_crypto_cipher_set_padding(ctx: Ctx<'_>, handle: u32, auto_padding: bool) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    table
        .get_mut(handle)
        .map_err(|e| throw_cipher_error(&ctx, e))?
        .set_padding(auto_padding)
        .map_err(|e| throw_cipher_error(&ctx, e))
}

fn host_crypto_cipher_set_aad<'js>(ctx: Ctx<'js>, handle: u32, aad: Value<'js>) -> Result<()> {
    let aad_bytes = read_bytes(&ctx, &aad, "aad must be a Uint8Array")?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    table
        .get_mut(handle)
        .map_err(|e| throw_cipher_error(&ctx, e))?
        .set_aad(aad_bytes)
        .map_err(|e| throw_cipher_error(&ctx, e))
}

fn host_crypto_cipher_set_plaintext_length<'js>(
    ctx: Ctx<'js>,
    handle: u32,
    plaintext_length: Opt<Value<'js>>,
) -> Result<()> {
    let plen = parse_ccm_plaintext_length(&ctx, &plaintext_length)?.ok_or_else(|| {
        throw_with_code(
            &ctx,
            Some("TypeError"),
            Some("ERR_INVALID_ARG_VALUE"),
            "The property 'options.plaintextLength' is invalid",
        )
    })?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    table
        .get_mut(handle)
        .map_err(|e| throw_cipher_error(&ctx, e))?
        .set_ccm_plaintext_length(plen)
        .map_err(|e| throw_cipher_error(&ctx, e))
}

fn host_crypto_cipher_set_tag<'js>(ctx: Ctx<'js>, handle: u32, tag: Value<'js>) -> Result<()> {
    let tag_bytes = read_bytes(&ctx, &tag, "tag must be a Uint8Array")?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.cipher_table.borrow_mut();
    table
        .get_mut(handle)
        .map_err(|e| throw_cipher_error(&ctx, e))?
        .set_tag(&tag_bytes)
        .map_err(|e| throw_cipher_error(&ctx, e))
}

fn host_crypto_cipher_auth_tag<'js>(ctx: Ctx<'js>, handle: u32) -> Result<TypedArray<'js, u8>> {
    let tag = Zeroizing::new({
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let table = state.cipher_table.borrow();
        table
            .get(handle)
            .map_err(|e| throw_cipher_error(&ctx, e))?
            .auth_tag()
            .map_err(|e| throw_cipher_error(&ctx, e))?
    });
    TypedArray::<u8>::new_copy(ctx, &tag)
}

fn host_crypto_cipher_close(ctx: Ctx<'_>, handle: u32) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.cipher_table.borrow_mut().close(handle);
    Ok(())
}

fn parse_zlib_level<'js>(ctx: &Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Option<u32>> {
    match arg.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, "level must be a number"))?;
            let raw = parse_non_neg_u64(ctx, num, "level")?;
            Ok(Some(u32::try_from(raw).unwrap_or(u32::MAX)))
        }
    }
}

fn parse_zlib_level_signed<'js>(ctx: &Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Option<i32>> {
    match arg.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, "level must be a number"))?;
            if !num.is_finite()
                || num.fract() != 0.0
                || num < f64::from(i32::MIN)
                || num > f64::from(i32::MAX)
            {
                return Err(throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "level must be a signed 32-bit integer",
                ));
            }
            Ok(Some(num as i32))
        }
    }
}

fn parse_zlib_max_output<'js>(ctx: &Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Option<usize>> {
    match arg.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, "maxOutputLength must be a number"))?;
            let raw = parse_non_neg_u64(ctx, num, "maxOutputLength")?;
            Ok(Some(usize::try_from(raw).unwrap_or(usize::MAX)))
        }
    }
}

fn parse_zlib_dictionary<'js>(ctx: &Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Option<Vec<u8>>> {
    match arg.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let bytes = read_bytes(ctx, &v, "dictionary must be a Uint8Array")?;
            let vec = bytes.to_vec();
            Ok(Some(vec))
        }
    }
}

type ZlibCompressFn = fn(&[u8], CompressOptions) -> std::result::Result<Vec<u8>, NodeCoreError>;
type ZlibDecompressFn =
    fn(&[u8], InflateOptions) -> std::result::Result<(Vec<u8>, usize), NodeCoreError>;

/// Null-prototype `{ data, bytesWritten }` envelope for decompression
/// results (consumed-input count for `info: true`).
fn zlib_decompress_envelope<'js>(ctx: &Ctx<'js>, out: (Vec<u8>, usize)) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set_prototype(None)?;
    obj.set("data", TypedArray::<u8>::new(ctx.clone(), out.0)?)?;
    obj.set("bytesWritten", out.1 as f64)?;
    Ok(obj)
}

fn zlib_compress<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
    op: ZlibCompressFn,
) -> Result<TypedArray<'js, u8>> {
    let opts = CompressOptions {
        level: parse_zlib_level(&ctx, level)?,
        window_bits: parse_zlib_opt_u32(&ctx, window_bits, "windowBits")?,
        dictionary: parse_zlib_dictionary(&ctx, dictionary)?,
        max_output: parse_zlib_max_output(&ctx, max_output)?,
    };
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        op(slice, opts).map_err(|e| throw_core_error(&ctx, e))
    })?;
    TypedArray::<u8>::new(ctx, out)
}

fn zlib_decompress<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
    op: ZlibDecompressFn,
) -> Result<Object<'js>> {
    let opts = InflateOptions {
        max_output: parse_zlib_max_output(&ctx, max_output)?,
        window_bits: parse_zlib_opt_u32(&ctx, window_bits, "windowBits")?,
        dictionary: parse_zlib_dictionary(&ctx, dictionary)?,
    };
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        op(slice, opts).map_err(|e| throw_core_error(&ctx, e))
    })?;
    zlib_decompress_envelope(&ctx, out)
}

fn host_zlib_gzip_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    zlib_compress(
        ctx,
        data,
        level,
        max_output,
        window_bits,
        Opt(None),
        zlib_gzip_with,
    )
}

fn host_zlib_gunzip_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    arg: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    let max_output = parse_zlib_max_output(&ctx, arg)?;
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        zlib_gunzip_with_consumed(slice, max_output).map_err(|e| throw_core_error(&ctx, e))
    })?;
    zlib_decompress_envelope(&ctx, out)
}

fn host_zlib_deflate_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    zlib_compress(
        ctx,
        data,
        level,
        max_output,
        window_bits,
        dictionary,
        zlib_deflate_with,
    )
}

fn host_zlib_inflate_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    zlib_decompress(
        ctx,
        data,
        max_output,
        window_bits,
        dictionary,
        zlib_inflate_with_consumed,
    )
}

fn host_zlib_deflate_raw_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    zlib_compress(
        ctx,
        data,
        level,
        max_output,
        window_bits,
        dictionary,
        zlib_deflate_raw_with,
    )
}

fn host_zlib_inflate_raw_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    zlib_decompress(
        ctx,
        data,
        max_output,
        window_bits,
        dictionary,
        zlib_inflate_raw_with_consumed,
    )
}

fn host_zlib_unzip_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    zlib_decompress(
        ctx,
        data,
        max_output,
        window_bits,
        dictionary,
        zlib_unzip_with_consumed,
    )
}

fn host_zlib_crc32<'js>(ctx: Ctx<'js>, data: Value<'js>, init: Opt<Value<'js>>) -> Result<f64> {
    let seed = match init.0 {
        Some(v) => parse_opt_non_neg_u64(&ctx, v, "value")?.map(|raw| {
            u32::try_from(raw).map_err(|_| {
                throw_with_code(
                    &ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "value must be an unsigned 32-bit integer",
                )
            })
        }),
        None => None,
    }
    .transpose()?;
    with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        Ok(f64::from(zlib_crc32(slice, seed)))
    })
}

fn parse_zlib_opt_u32<'js>(
    ctx: &Ctx<'js>,
    arg: Opt<Value<'js>>,
    name: &str,
) -> Result<Option<u32>> {
    match arg.0 {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, &format!("{name} must be a number")))?;
            let raw = parse_non_neg_u64(ctx, num, name)?;
            Ok(Some(u32::try_from(raw).unwrap_or(u32::MAX)))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn zlib_stream_opts_from_js<'js>(
    ctx: &Ctx<'js>,
    level: Opt<Value<'js>>,
    quality: Opt<Value<'js>>,
    lgwin: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
    strict_trailing: Opt<Value<'js>>,
) -> Result<ZlibStreamOptions> {
    let reject_trailing = match strict_trailing.0 {
        None => false,
        Some(v) if v.is_undefined() || v.is_null() => false,
        Some(v) if v.as_bool() == Some(true) => true,
        Some(v) if v.as_bool() == Some(false) => false,
        Some(v) => match v.as_number() {
            Some(0.0) => false,
            Some(1.0) => true,
            _ => {
                return Err(Exception::throw_type(ctx, "strictTrailing must be 0 or 1"));
            }
        },
    };
    Ok(ZlibStreamOptions {
        level: parse_zlib_level_signed(ctx, level)?,
        quality: parse_zlib_opt_u32(ctx, quality, "quality")?,
        lgwin: parse_zlib_opt_u32(ctx, lgwin, "lgwin")?,
        max_output: parse_zlib_max_output(ctx, max_output)?,
        window_bits: parse_zlib_opt_u32(ctx, window_bits, "windowBits")?,
        dictionary: parse_zlib_dictionary(ctx, dictionary)?,
        reject_trailing,
    })
}

fn with_zlib_table<'js, T>(
    ctx: &Ctx<'js>,
    f: impl FnOnce(&mut ZlibStreamTable) -> std::result::Result<T, NodeCoreError>,
) -> Result<T> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut table = state.zlib_streams.borrow_mut();
    f(&mut table).map_err(|err| throw_core_error(ctx, err))
}

fn host_zlib_brotli_compress_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    quality: Opt<Value<'js>>,
    lgwin: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    let quality = parse_zlib_opt_u32(&ctx, quality, "quality")?;
    let lgwin = parse_zlib_opt_u32(&ctx, lgwin, "lgwin")?;
    let max_output = parse_zlib_max_output(&ctx, max_output)?;
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        zlib_brotli_compress_with(slice, quality, lgwin, max_output)
            .map_err(|err| throw_core_error(&ctx, err))
    })?;
    TypedArray::<u8>::new(ctx, out)
}

fn host_zlib_brotli_decompress_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    arg: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    let max_output = parse_zlib_max_output(&ctx, arg)?;
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        zlib_brotli_decompress_with_consumed(slice, max_output)
            .map_err(|err| throw_core_error(&ctx, err))
    })?;
    zlib_decompress_envelope(&ctx, out)
}

fn host_zlib_zstd_compress_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    let level = parse_zlib_level_signed(&ctx, level)?;
    let max_output = parse_zlib_max_output(&ctx, max_output)?;
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        zlib_zstd_compress_with(slice, level, max_output).map_err(|err| throw_core_error(&ctx, err))
    })?;
    TypedArray::<u8>::new(ctx, out)
}

fn host_zlib_zstd_decompress_sync<'js>(
    ctx: Ctx<'js>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_log_max: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    let max_output = parse_zlib_max_output(&ctx, max_output)?;
    let window_log_max = parse_zlib_opt_u32(&ctx, window_log_max, "windowLogMax")?;
    let out = with_uint8_array_bytes_non_shared(&ctx, &data, "expected Uint8Array", |slice| {
        zlib_zstd_decompress_with_consumed(slice, max_output, window_log_max)
            .map_err(|err| throw_core_error(&ctx, err))
    })?;
    zlib_decompress_envelope(&ctx, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_zlib_stream_create<'js>(
    ctx: Ctx<'js>,
    kind: String,
    args: Rest<Value<'js>>,
) -> Result<u32> {
    let opt_at = |index: usize| Opt(args.0.get(index).cloned());
    let parsed = ZlibStreamKind::parse(&kind).map_err(|err| throw_core_error(&ctx, err))?;
    let opts = zlib_stream_opts_from_js(
        &ctx,
        opt_at(0),
        opt_at(1),
        opt_at(2),
        opt_at(3),
        opt_at(4),
        opt_at(5),
        opt_at(6),
    )?;
    with_zlib_table(&ctx, |table| table.create(parsed, opts))
}

#[cfg(not(target_arch = "wasm32"))]
fn host_zlib_stream_write<'js>(
    ctx: Ctx<'js>,
    id: u32,
    data: Value<'js>,
) -> Result<TypedArray<'js, u8>> {
    let bytes = read_bytes(&ctx, &data, "expected Uint8Array")?;
    let out = with_zlib_table(&ctx, |table| table.write(id, &bytes))?;
    TypedArray::<u8>::new(ctx, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_zlib_stream_finish<'js>(ctx: Ctx<'js>, id: u32) -> Result<TypedArray<'js, u8>> {
    let out = with_zlib_table(&ctx, |table| table.finish(id))?;
    TypedArray::<u8>::new(ctx, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_zlib_stream_flush<'js>(ctx: Ctx<'js>, id: u32, kind: i32) -> Result<TypedArray<'js, u8>> {
    let out = with_zlib_table(&ctx, |table| table.flush_kind(id, kind))?;
    TypedArray::<u8>::new(ctx, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_zlib_stream_destroy(ctx: Ctx<'_>, id: u32) -> Result<()> {
    with_zlib_table(&ctx, |table| {
        table.destroy(id);
        Ok(())
    })
}

fn host_util_is_proxy(value: Value<'_>) -> bool {
    value.is_proxy()
}

/// Pure class-id read. Does not invoke getters, proxies, or user code.
fn quickjs_class_id(value: &Value<'_>) -> u32 {
    // SAFETY: `JS_GetClassID` only reads the value tag/class. It does not run JS.
    unsafe { qjs::JS_GetClassID(value.as_raw()) }
}

/// `JS_CLASS_MODULE_NS` is the class immediately after `JS_CLASS_DATE` in the
/// vendored QuickJS enum. The sys bindings do not export those ids, and
/// declaring a probe module during host install re-enters the loader. A Date
/// is a real engine object, so the namespace class stays correct if earlier
/// classes shift, and it is never the plain-object class used by lookalikes.
fn module_namespace_class_id(ctx: &Ctx<'_>) -> Result<u32> {
    let date: Value<'_> = ctx.eval("new Date()")?;
    let date_id = quickjs_class_id(&date);
    if date_id == 0 {
        return Err(rquickjs::Error::Unknown);
    }
    Ok(date_id.saturating_add(1))
}

fn bind_class_brand<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    name: &str,
    class_id: u32,
) -> Result<()> {
    host.set(
        name,
        Function::new(ctx.clone(), move |value: Value<'_>| {
            value.is_object() && quickjs_class_id(&value) == class_id
        })?,
    )?;
    Ok(())
}

fn bind_class_brands<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    name: &str,
    class_ids: &[u32],
) -> Result<()> {
    let ids: Vec<u32> = class_ids.to_vec();
    host.set(
        name,
        Function::new(ctx.clone(), move |value: Value<'_>| {
            ids.contains(&quickjs_class_id(&value))
        })?,
    )?;
    Ok(())
}

/// Install side-effect-free `util.types` brand checks next to `utilIsProxy`.
/// Returns the shared trace-SIGINT state so the caller can store the same
/// `Arc` on [`NodeCompatState`] for `Drop` cleanup (R4).
fn install_util_brand_checks<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
) -> Result<Arc<LiteTraceSigIntState>> {
    host.set(
        "utilIsPromise",
        Function::new(ctx.clone(), |value: Value<'_>| value.is_promise())?,
    )?;
    // Native handled-mark (R3): QuickJS `JS_PromiseMarkAsHandled`
    // bypasses `constructor`/`then`/`Symbol.species`, works on frozen
    // promises, and never mutates the promise object.
    host.set(
        "utilMarkPromiseAsHandled",
        Function::new(ctx.clone(), |ctx: Ctx<'_>, value: Value<'_>| {
            if unsafe { !qjs::JS_IsPromise(value.as_raw()) } {
                return false;
            }
            // SAFETY: `ctx` and `value` are live for this call and the
            // promise was just brand-checked above.
            unsafe {
                qjs::JS_PromiseMarkAsHandled(ctx.as_raw().as_ptr(), value.as_raw());
            }
            true
        })?,
    )?;
    // Species-free promise reaction attach (R4): QuickJS
    // `JS_PromiseThen` creates an intrinsic (%Promise%) capability and
    // calls `perform_promise_then` directly - it never consults
    // `Promise.prototype.then`, the promise's `constructor`, or
    // `Symbol.species`, and it works on frozen Promise-subclass
    // instances. The derived promise is marked handled and freed (see
    // `crate::promise::observe_promise`) so callback errors cannot
    // create a spurious unhandled rejection. Non-promises and
    // non-function handlers return `false` so JS can fall back.
    host.set(
        "utilAttachPromiseReaction",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             value: Value<'js>,
             on_fulfilled: Value<'js>,
             on_rejected: Value<'js>|
             -> bool {
                if !value.is_promise() {
                    return false;
                }
                let Some(on_fulfilled) = on_fulfilled.into_function() else {
                    return false;
                };
                let Some(on_rejected) = on_rejected.into_function() else {
                    return false;
                };
                let raw_ctx = ctx.as_raw().as_ptr();
                // SAFETY: `raw_ctx` is live for this call and `value`,
                // `on_fulfilled`, and `on_rejected` are rooted handles
                // for this call; the promise was brand-checked above.
                let derived = unsafe {
                    qjs::JS_PromiseThen(
                        raw_ctx,
                        value.as_raw(),
                        on_fulfilled.as_raw(),
                        on_rejected.as_raw(),
                    )
                };
                if unsafe { qjs::JS_IsException(derived) } {
                    let _ = ctx.catch();
                    return false;
                }
                // SAFETY: `derived` is a live promise returned by
                // `JS_PromiseThen`; mark handled, then free our handle.
                unsafe {
                    qjs::JS_PromiseMarkAsHandled(raw_ctx, derived);
                    qjs::JS_FreeValue(raw_ctx, derived);
                }
                true
            },
        )?,
    )?;
    // Derived-returning variant for `performance.timerify`: same
    // species-free `JS_PromiseThen` attach, but the derived promise is
    // handed to JS WITHOUT marking it handled (ownership of the raw
    // reference transfers to the returned `Value`). The original promise
    // is marked handled by the attach; ignoring the returned derived
    // promise emits exactly one `unhandledRejection` (Node v26 parity).
    // Non-promises / non-function handlers yield `undefined` so JS can
    // fall back to its intrinsic-then path.
    host.set(
        "utilAttachPromiseReactionDerived",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             value: Value<'js>,
             on_fulfilled: Value<'js>,
             on_rejected: Value<'js>|
             -> Value<'js> {
                if !value.is_promise() {
                    return Value::new_undefined(ctx.clone());
                }
                let Some(on_fulfilled) = on_fulfilled.into_function() else {
                    return Value::new_undefined(ctx.clone());
                };
                let Some(on_rejected) = on_rejected.into_function() else {
                    return Value::new_undefined(ctx.clone());
                };
                let raw_ctx = ctx.as_raw().as_ptr();
                // SAFETY: `raw_ctx` is live for this call and `value`,
                // `on_fulfilled`, and `on_rejected` are rooted handles
                // for this call; the promise was brand-checked above.
                let derived = unsafe {
                    qjs::JS_PromiseThen(
                        raw_ctx,
                        value.as_raw(),
                        on_fulfilled.as_raw(),
                        on_rejected.as_raw(),
                    )
                };
                if unsafe { qjs::JS_IsException(derived) } {
                    let _ = ctx.catch();
                    return Value::new_undefined(ctx.clone());
                }
                // SAFETY: `derived` is a live, owned reference returned by
                // `JS_PromiseThen`; `Value::from_raw` takes ownership of
                // that reference (no extra free, no handled-mark).
                unsafe { Value::from_raw(ctx.clone(), derived) }
            },
        )?,
    )?;
    let trace_state = LiteTraceSigIntState::new_arc();
    {
        let trace_set = Arc::clone(&trace_state);
        host.set(
            "utilSetTraceSigInt",
            Function::new(ctx.clone(), move |ctx: Ctx<'_>, enabled: bool| {
                // Confinement (R4): workers and virtual-fs contexts must
                // never install a process-wide OS signal subscription.
                let confined = ctx
                    .userdata::<crate::vael::VaelState>()
                    .is_some_and(|state| state.in_virtual_fs)
                    || ctx
                        .userdata::<NodeCompatState>()
                        .is_some_and(|state| state.is_worker);
                if confined {
                    return false;
                }
                #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
                {
                    if enabled {
                        let mut guard = trace_set
                            .subscription
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            let pending = Arc::clone(&trace_set.pending);
                            match vaeljs_std::os::subscribe_signal(
                                vaeljs_std::os::Signal::SigInt,
                                Arc::new(move |_sig| {
                                    pending.fetch_add(1, std::sync::atomic::Ordering::Release);
                                }),
                            ) {
                                Ok(subscription) => *guard = Some(subscription),
                                Err(_) => return false,
                            }
                        }
                        true
                    } else {
                        let mut guard = trace_set
                            .subscription
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        *guard = None;
                        trace_set
                            .pending
                            .store(0, std::sync::atomic::Ordering::Release);
                        true
                    }
                }
                #[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
                {
                    let _ = &trace_set;
                    let _ = enabled;
                    false
                }
            })?,
        )?;
    }
    {
        let trace_pending = Arc::clone(&trace_state);
        host.set(
            "utilTraceSigIntPending",
            Function::new(ctx.clone(), move || {
                trace_pending
                    .pending
                    .swap(0, std::sync::atomic::Ordering::AcqRel) as u32
            })?,
        )?;
    }
    let map_iter: Value<'_> = ctx.eval("(new Map())[Symbol.iterator]()")?;
    let set_iter: Value<'_> = ctx.eval("(new Set())[Symbol.iterator]()")?;
    bind_class_brand(ctx, host, "utilIsMapIterator", quickjs_class_id(&map_iter))?;
    bind_class_brand(ctx, host, "utilIsSetIterator", quickjs_class_id(&set_iter))?;
    bind_class_brand(
        ctx,
        host,
        "utilIsModuleNamespaceObject",
        module_namespace_class_id(ctx)?,
    )?;
    // Function/generator brands by QuickJS class id (NUTIL-03): prototype
    // rewiring and `Symbol.toStringTag` forgery cannot satisfy them. Node
    // counts async generator functions as both async and generator, and
    // async generator objects as generator objects.
    let async_fn: Value<'_> = ctx.eval("(async function(){})")?;
    let async_gen_fn: Value<'_> = ctx.eval("(async function*(){})")?;
    let gen_fn: Value<'_> = ctx.eval("(function*(){})")?;
    let gen_obj: Value<'_> = ctx.eval("(function*(){})()")?;
    let async_gen_obj: Value<'_> = ctx.eval("(async function*(){})()")?;
    bind_class_brands(
        ctx,
        host,
        "utilIsAsyncFunction",
        &[quickjs_class_id(&async_fn), quickjs_class_id(&async_gen_fn)],
    )?;
    bind_class_brands(
        ctx,
        host,
        "utilIsGeneratorFunction",
        &[quickjs_class_id(&gen_fn), quickjs_class_id(&async_gen_fn)],
    )?;
    bind_class_brands(
        ctx,
        host,
        "utilIsGeneratorObject",
        &[quickjs_class_id(&gen_obj), quickjs_class_id(&async_gen_obj)],
    )?;
    // Arguments-object brand by QuickJS class id (Audit M-1): sloppy
    // `arguments` and strict (unmapped) `arguments` carry distinct
    // classes; a forged `Symbol.toStringTag` lookalike matches neither.
    let sloppy_args: Value<'_> = ctx.eval("(function(){return arguments})()")?;
    let strict_args: Value<'_> = ctx.eval("'use strict';(function(){return arguments})()")?;
    bind_class_brands(
        ctx,
        host,
        "utilIsArgumentsObject",
        &[
            quickjs_class_id(&sloppy_args),
            quickjs_class_id(&strict_args),
        ],
    )?;
    host.set(
        "utilIsNativeError",
        Function::new(ctx.clone(), |value: Value<'_>| {
            !value.is_proxy() && value.is_error()
        })?,
    )?;
    Ok(trace_state)
}

fn host_util_proxy_target<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<Value<'js>> {
    if !value.is_proxy() {
        return Ok(Value::new_undefined(ctx));
    }
    // SAFETY: `JS_GetProxyTarget` reads the proxy's internal target slot
    // without invoking traps. Revoked proxies yield `undefined`.
    let raw = unsafe { qjs::JS_GetProxyTarget(ctx.as_raw().as_ptr(), value.as_raw()) };
    if unsafe { qjs::JS_IsException(raw) } {
        let _ = ctx.catch();
        return Ok(Value::new_undefined(ctx));
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn host_util_proxy_handler<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<Value<'js>> {
    if !value.is_proxy() {
        return Ok(Value::new_undefined(ctx));
    }
    // SAFETY: `JS_GetProxyHandler` reads the internal handler slot without
    // invoking traps. Revoked proxies yield `undefined`.
    let raw = unsafe { qjs::JS_GetProxyHandler(ctx.as_raw().as_ptr(), value.as_raw()) };
    if unsafe { qjs::JS_IsException(raw) } {
        let _ = ctx.catch();
        return Ok(Value::new_undefined(ctx));
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn host_util_promise_state(ctx: Ctx<'_>, value: Value<'_>) -> String {
    // SAFETY: `JS_PromiseState` reads the promise's internal state slot;
    // it never reads `.then` or attaches reactions.
    let state = unsafe { qjs::JS_PromiseState(ctx.as_raw().as_ptr(), value.as_raw()) };
    if state == qjs::JSPromiseStateEnum_JS_PROMISE_FULFILLED {
        "fulfilled".to_owned()
    } else if state == qjs::JSPromiseStateEnum_JS_PROMISE_REJECTED {
        "rejected".to_owned()
    } else {
        "pending".to_owned()
    }
}

/// Per-context OS `SIGINT` subscription state for
/// `util.setTraceSigInt` (R3/R4). The same `Arc` is held by the host
/// function closures installed for this context and by
/// [`NodeCompatState`], whose `Drop` clears the subscription (matching
/// the V8 runtime's `OpState` drop). The dispatcher-thread callback
/// only bumps a counter.
///
/// The real subscription slot exists only with `vael-os` on non-wasm
/// targets; otherwise (solo `node-compat`, `wasm32`) this is a stub
/// whose pending counter never moves, so `utilSetTraceSigInt` returns
/// `false` and `utilTraceSigIntPending` returns `0`.
#[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
struct LiteTraceSigIntState {
    pending: Arc<std::sync::atomic::AtomicUsize>,
    subscription: Mutex<Option<vaeljs_std::os::Subscription>>,
}

#[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
struct LiteTraceSigIntState {
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl LiteTraceSigIntState {
    fn new_arc() -> Arc<Self> {
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        {
            Arc::new(Self {
                pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                subscription: Mutex::new(None),
            })
        }
        #[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
        {
            Arc::new(Self {
                pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            })
        }
    }

    fn clear_subscription(&self) {
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        {
            let mut guard = self.subscription.lock().unwrap_or_else(|e| e.into_inner());
            *guard = None;
        }
        #[cfg(not(all(feature = "vael-os", not(target_arch = "wasm32"))))]
        {
            // Stub build: no subscription was ever installed.
        }
    }
}

fn host_util_promise_result<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<Value<'js>> {
    if !value.is_promise() {
        return Ok(Value::new_undefined(ctx));
    }
    // SAFETY: `JS_PromiseResult` returns the internal result slot without
    // marking the promise handled (unlike the fork's throwing helper).
    let raw = unsafe { qjs::JS_PromiseResult(ctx.as_raw().as_ptr(), value.as_raw()) };
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn host_tty_isatty(
    stdout: Option<&crate::runtime::StdoutSink>,
    stderr: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    stdin_terminal: Option<bool>,
    fd: i32,
) -> bool {
    match fd {
        0 => match force_tty {
            Some(forced) => forced,
            None => stdin_terminal.unwrap_or_else(|| tty_isatty(i64::from(fd))),
        },
        1 => crate::runtime::is_stdout_tty(stdout, force_tty, false),
        2 => crate::runtime::is_stderr_tty(stderr, force_tty),
        _ => tty_isatty(i64::from(fd)),
    }
}

// ---------------------------------------------------------------------------
// Async host helpers (non-wasm32)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
const MAX_PENDING_NODE_CRYPTO_JOBS: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const MAX_PENDING_NODE_CRYPTO_BYTES: usize = 64 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const WATCH_POLL_INTERVAL_MS: u64 = 50;
#[cfg(not(target_arch = "wasm32"))]
const MAX_OPEN_WATCHERS: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const MAX_WATCH_DEPTH: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const MAX_WATCH_ENTRIES: usize = 10_000;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct NodeCryptoBudgetState {
    pending_jobs: usize,
    pending_bytes: usize,
    kdf_jobs: usize,
    kdf_bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
const MAX_PENDING_KDF_JOBS: usize = 64;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct NodeCryptoAsyncBudget {
    state: Mutex<NodeCryptoBudgetState>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NodeCryptoAsyncBudget {
    fn reserve(self: &Arc<Self>, bytes: usize) -> Option<NodeCryptoReservation> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.pending_jobs >= MAX_PENDING_NODE_CRYPTO_JOBS {
            return None;
        }
        let next_bytes = guard.pending_bytes.checked_add(bytes)?;
        if next_bytes > MAX_PENDING_NODE_CRYPTO_BYTES && guard.pending_jobs > 0 {
            return None;
        }
        guard.pending_jobs += 1;
        guard.pending_bytes = next_bytes;
        Some(NodeCryptoReservation {
            budget: Arc::clone(self),
            bytes,
            kdf: false,
        })
    }

    /// Reserve from the heavy-KDF pool (pbkdf2/scrypt), bounded separately
    /// from fast operations (randomBytes/hkdf) so one large derivation can
    /// never starve them.
    #[cfg(not(target_arch = "wasm32"))]
    fn reserve_kdf(self: &Arc<Self>, bytes: usize) -> Option<NodeCryptoReservation> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.kdf_jobs >= MAX_PENDING_KDF_JOBS {
            return None;
        }
        let next_bytes = guard.kdf_bytes.checked_add(bytes)?;
        if next_bytes > MAX_PENDING_NODE_CRYPTO_BYTES && guard.kdf_jobs > 0 {
            return None;
        }
        guard.kdf_jobs += 1;
        guard.kdf_bytes = next_bytes;
        Some(NodeCryptoReservation {
            budget: Arc::clone(self),
            bytes,
            kdf: true,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct NodeCryptoReservation {
    budget: Arc<NodeCryptoAsyncBudget>,
    bytes: usize,
    kdf: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for NodeCryptoReservation {
    fn drop(&mut self) {
        let mut guard = self.budget.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.kdf {
            guard.kdf_jobs = guard.kdf_jobs.saturating_sub(1);
            guard.kdf_bytes = guard.kdf_bytes.saturating_sub(self.bytes);
        } else {
            guard.pending_jobs = guard.pending_jobs.saturating_sub(1);
            guard.pending_bytes = guard.pending_bytes.saturating_sub(self.bytes);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn make_error_value<'js>(
    ctx: &Ctx<'js>,
    kind: Option<&str>,
    code: Option<&str>,
    message: &str,
) -> Result<Value<'js>> {
    match (kind, code) {
        (Some("RangeError"), _) => {
            let _ = Exception::throw_range(ctx, message);
            let exc = ctx.catch();
            if let (Some(c), Some(obj)) = (code, exc.as_object()) {
                let _ = obj.prop(
                    "code",
                    Property::from(c).writable().enumerable().configurable(),
                );
            }
            Ok(exc)
        }
        (Some("TypeError"), _) => {
            let _ = Exception::throw_type(ctx, message);
            let exc = ctx.catch();
            if let (Some(c), Some(obj)) = (code, exc.as_object()) {
                let _ = obj.prop(
                    "code",
                    Property::from(c).writable().enumerable().configurable(),
                );
            }
            Ok(exc)
        }
        (_, Some(c)) => make_coded_error(ctx, None, c, message),
        (_, None) => {
            let _ = Exception::throw_message(ctx, message);
            Ok(ctx.catch())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fs_error_outcome<'js>(ctx: &Ctx<'js>, err: FsError) -> Result<crate::reactor::JsOutcome<'js>> {
    let val = make_error_value(ctx, None, Some(fs_error_code_str(&err)), &err.to_string())?;
    Ok(crate::reactor::JsOutcome::Reject(val))
}

#[cfg(not(target_arch = "wasm32"))]
fn core_error_outcome<'js>(
    ctx: &Ctx<'js>,
    err: NodeCoreError,
) -> Result<crate::reactor::JsOutcome<'js>> {
    let kind = match err.code() {
        NodeCoreErrorCode::InputTooLarge => Some("RangeError"),
        NodeCoreErrorCode::InvalidEncoding => Some("TypeError"),
        _ => None,
    };
    let val = make_error_value(ctx, kind, Some(node_error_code_str(&err)), &err.to_string())?;
    Ok(crate::reactor::JsOutcome::Reject(val))
}

fn rejected_promise<'js>(ctx: &Ctx<'js>, err: Value<'js>) -> Result<Value<'js>> {
    let (promise, _, reject) = Promise::new(ctx)?;
    let _ = reject.call::<_, Value<'js>>((err,))?;
    Ok(promise.into_value())
}

#[cfg(not(target_arch = "wasm32"))]
fn catch_to_rejected_promise<'js>(
    ctx: &Ctx<'js>,
    f: impl FnOnce(&Ctx<'js>) -> Result<Value<'js>>,
) -> Result<Value<'js>> {
    match f(ctx) {
        Ok(val) => Ok(val),
        Err(rquickjs::Error::Exception) if ctx.has_exception() => {
            let exc = ctx.catch();
            rejected_promise(ctx, exc)
        }
        Err(err) => Err(err),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_node_async<'js, T: Send + 'static>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    work: impl FnOnce() -> T + Send + 'static,
    to_js: impl for<'a> FnOnce(&Ctx<'a>, T) -> Result<crate::reactor::JsOutcome<'a>> + Send + 'static,
) -> Result<Value<'js>> {
    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, promise) = reactor_ref.create_promise(ctx, false, None)?;
    let job = Box::new(move || {
        let output = work();
        completions.push_resolve(op_id, Box::new(move |ctx| to_js(ctx, output)));
    });
    if let Err(err) = reactor_ref.spawn_worker(job) {
        let _ = reactor_ref.cancel_op(op_id);
        let msg = match err {
            crate::reactor::WorkerDispatchError::QueueFull => {
                "too many pending asynchronous operations"
            }
            crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
        };
        let val = make_error_value(ctx, None, Some("EAGAIN"), msg)?;
        return rejected_promise(ctx, val);
    }
    Ok(promise.into_value())
}

// ---------------------------------------------------------------------------
// node:fs/promises async host bindings
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_read_file_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            let options = ReadOptions {
                max_bytes: Some(DEFAULT_MAX_FS_READ_BYTES),
            };
            if checked {
                read_file_checked_nofollow(&resolved, options)
            } else {
                read_file(resolved, options)
            }
        },
        |ctx, res| match res {
            Ok(bytes) => Ok(crate::reactor::JsOutcome::Resolve(
                TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value(),
            )),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(all(feature = "npm", not(target_arch = "wasm32")))]
fn host_fs_npm_read_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let file = with_npm_fs_entry(ctx, &path, |entry| entry.file())?;
        if file.size() > DEFAULT_MAX_FS_READ_BYTES {
            return Err(throw_with_code(
                ctx,
                None,
                Some("ERR_FS_FILE_TOO_LARGE"),
                "npm virtual file exceeds the read limit",
            ));
        }
        // Include a minimum charge for the job and its queued completion so
        // even empty files cannot build up an unbounded queue.
        let completions = reactor.borrow().completions_handle();
        let reservation = completions
            .reserve_bytes_with_cap(
                file.size().max(4096) as usize,
                NPM_VIRTUAL_AGGREGATE_READ_BYTES as usize,
            )
            .map_err(|_| {
                throw_with_code(
                    ctx,
                    None,
                    Some("EAGAIN"),
                    "npm virtual read budget exceeded",
                )
            })?;
        spawn_node_async(
            ctx,
            reactor,
            // The completion converter owns the reservation until delivery,
            // or until the pending job/completion is dropped.
            move || (file.read(DEFAULT_MAX_FS_READ_BYTES as usize), reservation),
            |ctx, (result, _reservation)| match result {
                Ok(bytes) => {
                    let snapshot = Object::new(ctx.clone())?;
                    snapshot.set_prototype(None)?;
                    snapshot.set("bytes", TypedArray::<u8>::new(ctx.clone(), bytes)?)?;
                    Ok(crate::reactor::JsOutcome::Resolve(snapshot.into_value()))
                }
                Err(error) => Ok(crate::reactor::JsOutcome::Reject(make_error_value(
                    ctx,
                    None,
                    Some(error.code()),
                    &error.to_string(),
                )?)),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_write_file_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    data: Value<'js>,
    append: bool,
    mode: u32,
    flags: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (create, create_new, truncate, open_flags) = parse_write_file_flags(ctx, flags)?;
        let bytes = read_bytes(ctx, &data, "data must be a Uint8Array")?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Write,
            &path,
            false,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let write_options = WriteOptions {
                    create,
                    create_new,
                    append,
                    truncate,
                    open_flags,
                };
                if checked {
                    write_file_checked_nofollow(&resolved, &bytes, write_options, mode)
                } else {
                    write_file_with_creation_mode(resolved, &bytes, write_options, mode)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_stat_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    follow: bool,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        !follow,
    )?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                stat_checked_nofollow(&resolved, follow)
            } else if follow {
                stat(resolved)
            } else {
                lstat(resolved)
            }
        },
        |ctx, res| match res {
            Ok(info) => Ok(crate::reactor::JsOutcome::Resolve(
                stat_to_js(ctx, info)?.into_value(),
            )),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_readdir_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let resolved_text = resolved.to_string_lossy().into_owned();
    let snap = crate::perm_state::snapshot(&ctx);
    let checked = !snap.fast_path;
    let resolved_path = resolved.clone();
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            let entries = if checked {
                read_dir_checked_nofollow(&resolved_path)?
            } else {
                read_dir(&resolved_text)?
            };
            let entries: Vec<_> = entries
                .into_iter()
                .filter(|entry| {
                    let child = std::path::Path::new(&resolved_text).join(&entry.name);
                    lite_entry_visible(&snap, &child.to_string_lossy(), entry.is_directory)
                })
                .collect();
            Ok::<_, FsError>((entries, resolved_text))
        },
        |ctx, res| match res {
            Ok((entries, path)) => {
                resolve_dir_entries(ctx, dir_entries_to_js(ctx, entries, &path)?)
            }
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_dir_entries<'js>(
    ctx: &Ctx<'js>,
    entries: Array<'js>,
) -> Result<crate::reactor::JsOutcome<'js>> {
    entries
        .as_object()
        .prop("then", Property::from(Value::new_undefined(ctx.clone())))?;
    Ok(crate::reactor::JsOutcome::Resolve(entries.into_value()))
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_readdir_recursive_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let snap = crate::perm_state::snapshot(&ctx);
    let resolved_text = resolved.to_string_lossy().into_owned();
    let root_for_filter = resolved_text.clone();
    let checked = !snap.fast_path;
    let resolved_path = resolved.clone();
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            let listed = if checked {
                read_dir_recursive_checked_nofollow(&resolved_path)?
            } else {
                read_dir_recursive(&resolved_text)?
            };
            Ok::<_, FsError>(
                listed
                    .into_iter()
                    .filter(|entry| {
                        let child =
                            std::path::Path::new(&root_for_filter).join(&entry.relative_path);
                        lite_entry_visible(&snap, &child.to_string_lossy(), entry.is_directory)
                    })
                    .collect(),
            )
        },
        |ctx, res| match res {
            Ok(entries) => resolve_dir_entries(ctx, recursive_entries_to_js(ctx, entries)?),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_utimes_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    atime: f64,
    mtime: f64,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                utimes_checked_nofollow(&resolved, atime, mtime, true)
            } else {
                utimes(resolved, atime, mtime)
            }
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_mkdir_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    recursive: bool,
    mode: u32,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                mkdir_checked_nofollow(&resolved, recursive, Some(mode & 0o7777))
            } else {
                mkdir_with_mode(
                    resolved.to_string_lossy().into_owned(),
                    recursive,
                    Some(mode & 0o7777),
                )
            }
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_rm_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    recursive: bool,
    force: bool,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if recursive {
        lite_rm_prewalk(&ctx, &resolved)?;
    }
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            let result = if checked {
                remove_checked_nofollow(&resolved, RemoveOptions { recursive })
            } else {
                remove(
                    resolved.to_string_lossy().into_owned(),
                    RemoveOptions { recursive },
                )
            };
            match result {
                Ok(()) => Ok(()),
                Err(err) if force && err.code() == FsErrorCode::NotFound => Ok(()),
                Err(err) => Err(err),
            }
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_unlink_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || -> std::result::Result<(), (Option<&'static str>, String)> {
            let map_err = |e: FsError| (Some(fs_error_code_str(&e)), e.to_string());
            if checked {
                if stat_checked_nofollow(&resolved, false)
                    .map(|info| info.is_directory)
                    .unwrap_or(false)
                {
                    return Err((
                        Some("EISDIR"),
                        "illegal operation on a directory, unlink".to_owned(),
                    ));
                }
                return unlink_checked_nofollow(&resolved).map_err(map_err);
            }
            let path = &resolved;
            let info = lstat(path).map_err(map_err)?;
            if info.is_directory {
                return Err((
                    Some("EISDIR"),
                    "illegal operation on a directory, unlink".to_owned(),
                ));
            }
            remove(path.clone(), RemoveOptions { recursive: false }).map_err(map_err)
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err((code, msg)) => {
                let val = make_error_value(ctx, None, code, &msg)?;
                Ok(crate::reactor::JsOutcome::Reject(val))
            }
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_rename_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    old_path: String,
    new_path: String,
) -> Result<Value<'js>> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &old_path,
        true,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &old_path,
        true,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &new_path,
        true,
    )?;
    lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &new_path,
        true,
    )?;
    lite_move_prewalk(&ctx, &src_resolved, &dest_resolved)?;
    lite_ensure_directory_rename_atomic(&ctx, &src_resolved)?;
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                rename_checked_nofollow(&src_resolved, &dest_resolved)
            } else {
                rename(
                    src_resolved.to_string_lossy().into_owned(),
                    dest_resolved.to_string_lossy().into_owned(),
                )
            }
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_copy_file_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    src: String,
    dest: String,
    overwrite: bool,
) -> Result<Value<'js>> {
    let src_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &src,
        false,
    )?;
    let dest_resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    if overwrite {
        lite_fs_check(
            &ctx,
            vaeljs_module_policy::permissions::FsVerb::Remove,
            &dest,
            false,
        )?;
    }
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                copy_file_checked_nofollow(&src_resolved, &dest_resolved, CopyOptions { overwrite })
            } else {
                copy_file(
                    src_resolved.to_string_lossy().into_owned(),
                    dest_resolved.to_string_lossy().into_owned(),
                    CopyOptions { overwrite },
                )
            }
        },
        |ctx, res| match res {
            Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                ctx.clone(),
            ))),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_realpath_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?;
    spawn_node_async(
        &ctx,
        reactor,
        move || realpath(resolved),
        |ctx, res| match res {
            Ok(p) => match path_to_string(ctx, p) {
                Ok(s) => Ok(crate::reactor::JsOutcome::Resolve(
                    JsString::from_str(ctx.clone(), &s)?.into_value(),
                )),
                Err(_) => {
                    let exc = ctx.catch();
                    Ok(crate::reactor::JsOutcome::Reject(exc))
                }
            },
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_mkdtemp_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    prefix: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &prefix,
        false,
    )?
    .to_string_lossy()
    .into_owned();
    let checked = !crate::perm_state::snapshot(&ctx).fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                mkdtemp_checked(&resolved)
            } else {
                mkdtemp(&resolved)
            }
        },
        |ctx, res| match res {
            Ok(p) => match path_to_string(ctx, p) {
                Ok(s) => Ok(crate::reactor::JsOutcome::Resolve(
                    JsString::from_str(ctx.clone(), &s)?.into_value(),
                )),
                Err(_) => {
                    let exc = ctx.catch();
                    Ok(crate::reactor::JsOutcome::Reject(exc))
                }
            },
            Err(err) => core_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_mkstemp_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    prefix: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Write,
        &prefix,
        false,
    )?
    .to_string_lossy()
    .into_owned();
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let fd_table = Arc::clone(&state.fd_table);
    let checked = !state.permission_fast_path;
    spawn_node_async(
        &ctx,
        reactor,
        move || {
            if checked {
                mkstemp_checked(&resolved, &fd_table)
            } else {
                mkstemp(&resolved, &fd_table)
            }
        },
        |ctx, res| match mkstemp_result_to_js(ctx, res) {
            Ok(obj) => Ok(crate::reactor::JsOutcome::Resolve(obj.into_value())),
            Err(_) => {
                let exc = ctx.catch();
                Ok(crate::reactor::JsOutcome::Reject(exc))
            }
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_open_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    flags: Value<'js>,
    mode: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (flag_bits, mode_bits) = parse_open_args(ctx, flags, mode)?;
        let flag_value = |name: &str| {
            open_flag_constants()
                .into_iter()
                .find(|(n, _)| n == &name)
                .map_or(0, |(_, v)| v)
        };
        let accmode = flag_bits & 3;
        let readable = accmode == 0 || accmode == 2;
        let writable = accmode == 1
            || accmode == 2
            || (flag_bits & flag_value("O_CREAT")) != 0
            || (flag_bits & flag_value("O_TRUNC")) != 0
            || (flag_bits & flag_value("O_APPEND")) != 0;
        let resolved = if readable && !writable {
            lite_fs_check(
                ctx,
                vaeljs_module_policy::permissions::FsVerb::Read,
                &path,
                false,
            )?
        } else if writable && !readable {
            lite_fs_check(
                ctx,
                vaeljs_module_policy::permissions::FsVerb::Write,
                &path,
                false,
            )?
        } else {
            lite_fs_check(
                ctx,
                vaeljs_module_policy::permissions::FsVerb::Read,
                &path,
                false,
            )?;
            lite_fs_check(
                ctx,
                vaeljs_module_policy::permissions::FsVerb::Write,
                &path,
                false,
            )?
        };
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    fd_table.open_checked_nofollow(&resolved, flag_bits, mode_bits)
                } else {
                    fd_table.open(&resolved, flag_bits, mode_bits)
                }
            },
            |ctx, res| match res {
                Ok(fd) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_number(
                    ctx.clone(),
                    f64::from(fd),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_read_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    target_view: Value<'js>,
    position: Opt<Value<'js>>,
    big_position: Opt<Option<String>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let pos = match (position.0, big_position.0.flatten()) {
            (_, Some(text)) => Some(text.parse::<u64>().map_err(|_| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "position is out of range",
                )
            })?),
            (Some(value), None) => parse_opt_non_neg_u64(ctx, value, "position")?,
            (None, None) => None,
        };
        // Pre-flight mutability validation (SEC-L6): reject shared /
        // immutable buffers BEFORE dispatching the read, so file
        // offsets and pipes are never advanced for a target that
        // completion-time re-validation would reject anyway.
        let max_len =
            with_uint8_array_bytes_mut(ctx, &target_view, "expected Uint8Array", |s| Ok(s.len()))?;
        validate_read_position(ctx, pos, max_len)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "read")?;

        let mut reactor_ref = reactor.borrow_mut();
        let completions = reactor_ref.completions_handle();
        let (op_id, promise) = reactor_ref.create_promise(ctx, false, None)?;
        state
            .pending_read_targets
            .borrow_mut()
            .insert(op_id, Persistent::save(ctx, target_view));

        let job = Box::new(move || {
            type ReadAsyncResult =
                std::result::Result<Vec<u8>, (Option<&'static str>, Option<&'static str>, String)>;
            let res: ReadAsyncResult = (|| {
                let mut buf = Vec::new();
                buf.try_reserve_exact(max_len).map_err(|_| {
                    (
                        Some("RangeError"),
                        Some("ENOMEM"),
                        "read buffer allocation failed".to_owned(),
                    )
                })?;
                buf.resize(max_len, 0);
                let n = fd_table
                    .read(fd, &mut buf, pos)
                    .map_err(|e| (None, Some(fs_error_code_str(&e)), e.to_string()))?;
                buf.truncate(n);
                Ok(buf)
            })();
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let target_root = ctx
                        .userdata::<NodeCompatState>()
                        .and_then(|s| s.pending_read_targets.borrow_mut().remove(&op_id));
                    match res {
                        Ok(data) => {
                            let Some(root) = target_root else {
                                let val = make_error_value(
                                    ctx,
                                    None,
                                    Some("EIO"),
                                    "read target buffer missing",
                                )?;
                                return Ok(crate::reactor::JsOutcome::Reject(val));
                            };
                            // Re-validate the target at completion time
                            // (detached/immutable/shared): failures reject
                            // the promise instead of escaping the reactor
                            // as an uncaught exception.
                            let copy_result = (|| -> Result<usize> {
                                let view = root.restore(ctx)?;
                                with_uint8_array_bytes_mut(
                                    ctx,
                                    &view,
                                    "expected Uint8Array",
                                    |slice| {
                                        let len = data.len().min(slice.len());
                                        slice[..len].copy_from_slice(&data[..len]);
                                        Ok(len)
                                    },
                                )
                            })();
                            match copy_result {
                                Ok(copy_len) => Ok(crate::reactor::JsOutcome::Resolve(
                                    Value::new_number(ctx.clone(), copy_len as f64),
                                )),
                                Err(_) => {
                                    let exc = ctx.catch();
                                    Ok(crate::reactor::JsOutcome::Reject(exc))
                                }
                            }
                        }
                        Err((kind, code, msg)) => {
                            let val = make_error_value(ctx, kind, code, &msg)?;
                            Ok(crate::reactor::JsOutcome::Reject(val))
                        }
                    }
                }),
            );
        });
        if let Err(err) = reactor_ref.spawn_worker(job) {
            let _ = reactor_ref.cancel_op(op_id);
            state.pending_read_targets.borrow_mut().remove(&op_id);
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => {
                    "too many pending asynchronous operations"
                }
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let val = make_error_value(ctx, None, Some("EAGAIN"), msg)?;
            return rejected_promise(ctx, val);
        }
        Ok(promise.into_value())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_write_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    data: Value<'js>,
    position: Opt<Value<'js>>,
    big_position: Opt<Option<String>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let pos = match (position.0, big_position.0.flatten()) {
            (_, Some(text)) => Some(text.parse::<u64>().map_err(|_| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "position is out of range",
                )
            })?),
            (Some(value), None) => parse_opt_non_neg_u64(ctx, value, "position")?,
            (None, None) => None,
        };
        let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "write")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.write(fd, &bytes, pos),
            |ctx, res| match res {
                Ok(n) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_number(
                    ctx.clone(),
                    n as f64,
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_close_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.close(fd),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_fstat_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "stat")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.fstat(fd),
            |ctx, res| match res {
                Ok(info) => Ok(crate::reactor::JsOutcome::Resolve(
                    stat_to_js(ctx, info)?.into_value(),
                )),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_fsync_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.fsync(fd),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_ftruncate_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    len: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let len = parse_non_neg_u64(ctx, len, "len")?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "truncate")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.ftruncate(fd, len),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_fchmod_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    mode: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let mode_u32 = parse_mode_u32(ctx, mode)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "metadata")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.fchmod(fd, mode_u32),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_truncate_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    len: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let len = parse_non_neg_u64(ctx, len, "len")?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Write,
            &path,
            false,
        )?;
        lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &resolved.to_string_lossy(),
            false,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    truncate_checked_nofollow(&resolved, len)
                } else {
                    truncate(resolved.to_string_lossy().into_owned(), len)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_access_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    mode: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let mode_u32 = parse_mode_u32(ctx, mode)?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();
        spawn_node_async(
            ctx,
            reactor,
            move || access(resolved, mode_u32),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_symlink_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    target: String,
    path: String,
    kind: Opt<Option<String>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let snap = crate::perm_state::snapshot(ctx);
        let dest_resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Link,
            &path,
            false,
        )?;
        lite_symlink_target_check(ctx, &snap, &target, &dest_resolved)?;
        let dest_text = dest_resolved.to_string_lossy().into_owned();
        let symlink_kind = parse_symlink_kind(ctx, kind)?;
        let checked = !snap.fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    symlink_checked_nofollow(
                        std::path::Path::new(&target),
                        std::path::Path::new(&dest_text),
                        Some(symlink_kind),
                    )
                } else {
                    symlink(target, dest_text, symlink_kind)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_readlink_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        true,
    )?
    .to_string_lossy()
    .into_owned();
    spawn_node_async(
        &ctx,
        reactor,
        move || readlink(resolved),
        |ctx, res| match res {
            Ok(target) => Ok(crate::reactor::JsOutcome::Resolve(
                JsString::from_str(ctx.clone(), &target)?.into_value(),
            )),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_chmod_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    mode: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let mode_u32 = parse_mode_u32(ctx, mode)?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            false,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    chmod_checked_nofollow(&resolved, mode_u32, true)
                } else {
                    chmod(resolved, mode_u32)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_cp_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    src: String,
    dest: String,
    opts_obj: Object<'js>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let src_resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &src,
            false,
        )?;
        let dest_resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Write,
            &dest,
            false,
        )?;
        lite_cp_prewalk(ctx, &src_resolved, &dest_resolved)?;
        let cp_opts = parse_cp_options(&opts_obj)?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        let is_file = stat_checked_nofollow(&src_resolved, false)
            .map(|info| info.is_file)
            .unwrap_or(false);
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked && is_file && !cp_opts.dereference {
                    return copy_file_checked_nofollow(
                        &src_resolved,
                        &dest_resolved,
                        CopyOptions {
                            overwrite: cp_opts.force,
                        },
                    );
                }
                let src_text = src_resolved.to_string_lossy().into_owned();
                let dest_text = dest_resolved.to_string_lossy().into_owned();
                cp(src_text, dest_text, &cp_opts)
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_link_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    existing_path: String,
    new_path: String,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let src_text = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &existing_path,
            false,
        )?
        .to_string_lossy()
        .into_owned();
        lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Link,
            &existing_path,
            false,
        )?;
        let dest_text = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Link,
            &new_path,
            false,
        )?
        .to_string_lossy()
        .into_owned();
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    link_checked_nofollow(
                        std::path::Path::new(&src_text),
                        std::path::Path::new(&dest_text),
                    )
                } else {
                    link(src_text, dest_text)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_chown_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let uid = parse_owner_id(ctx, uid, "uid")?;
        let gid = parse_owner_id(ctx, gid, "gid")?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            false,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    chown_checked_nofollow(&resolved, uid, gid, true)
                } else {
                    chown(resolved, uid, gid)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_lchown_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let uid = parse_owner_id(ctx, uid, "uid")?;
        let gid = parse_owner_id(ctx, gid, "gid")?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            true,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    chown_checked_nofollow(&resolved, uid, gid, false)
                } else {
                    lchown(resolved, uid, gid)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_lchmod_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    mode: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let mode_u32 = parse_mode_u32(ctx, mode)?;
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            true,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    chmod_checked_nofollow(&resolved, mode_u32, false)
                } else {
                    lchmod(resolved, mode_u32)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_lutimes_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
    atime: f64,
    mtime: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let resolved = lite_fs_check(
            ctx,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            true,
        )?;
        let checked = !crate::perm_state::snapshot(ctx).fast_path;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                if checked {
                    utimes_checked_nofollow(&resolved, atime, mtime, false)
                } else {
                    lutimes(resolved, atime, mtime)
                }
            },
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_statfs_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    path: String,
) -> Result<Value<'js>> {
    let resolved = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?
    .to_string_lossy()
    .into_owned();
    spawn_node_async(
        &ctx,
        reactor,
        move || statfs(resolved),
        |ctx, res| match res {
            Ok(info) => Ok(crate::reactor::JsOutcome::Resolve(
                statfs_to_js(ctx, info)?.into_value(),
            )),
            Err(err) => fs_error_outcome(ctx, err),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_fchown_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    uid: Opt<Value<'js>>,
    gid: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let uid = parse_owner_id(ctx, uid, "uid")?;
        let gid = parse_owner_id(ctx, gid, "gid")?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "metadata")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.fchown(fd, uid, gid),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_futimes_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
    atime: f64,
    mtime: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        lite_check_fd(ctx, &fd_table, fd, "metadata")?;
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.futimes(fd, atime, mtime),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_fdatasync_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    fd: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let fd = parse_fd_arg(ctx, fd)?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let fd_table = Arc::clone(&state.fd_table);
        spawn_node_async(
            ctx,
            reactor,
            move || fd_table.fdatasync(fd),
            |ctx, res| match res {
                Ok(()) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_undefined(
                    ctx.clone(),
                ))),
                Err(err) => fs_error_outcome(ctx, err),
            },
        )
    })
}

// ---------------------------------------------------------------------------
// node:fs / node:fs/promises polling watcher (non-wasm32)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, PartialEq, Eq)]
struct WatchFileSnap {
    is_dir: bool,
    modified: Option<SystemTime>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
enum WatchTargetSnap {
    File {
        name: String,
        state: Option<WatchFileSnap>,
    },
    Dir(BTreeMap<String, WatchFileSnap>),
}

#[cfg(not(target_arch = "wasm32"))]
struct WatchState {
    path: PathBuf,
    /// The anchored canonical path authorized at creation (`fs:watch`),
    /// rechecked against the live engine on every poll.
    canonical_path: PathBuf,
    recursive: bool,
    snapshot: WatchTargetSnap,
    native: Option<FsNativeWatch>,
}

#[cfg(not(target_arch = "wasm32"))]
struct WatchEvent {
    event_type: &'static str,
    filename: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
struct WatcherSlotGuard {
    counter: Arc<AtomicUsize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WatcherSlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn map_watch_io_error(context: &'static str, err: std::io::Error) -> (&'static str, String) {
    let code = match err.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        std::io::ErrorKind::NotADirectory => "ENOTDIR",
        std::io::ErrorKind::IsADirectory => "EISDIR",
        _ => "EIO",
    };
    (code, format!("{context}: {err}"))
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_dir_snapshot(
    root: &Path,
    recursive: bool,
) -> std::result::Result<BTreeMap<String, WatchFileSnap>, (&'static str, String)> {
    let mut map = BTreeMap::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|e| map_watch_io_error("watch directory", e))?;
        for item in entries {
            let Ok(entry) = item else { continue };
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            let entry_path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&entry_path) else {
                continue;
            };
            let is_dir = meta.is_dir();
            if map.len() >= MAX_WATCH_ENTRIES {
                return Err((
                    "ERR_OUT_OF_RANGE",
                    format!("watch tree exceeds maximum entries ({MAX_WATCH_ENTRIES})"),
                ));
            }
            map.insert(
                rel.clone(),
                WatchFileSnap {
                    is_dir,
                    modified: meta.modified().ok(),
                    len: meta.len(),
                },
            );
            if recursive && is_dir {
                if depth >= MAX_WATCH_DEPTH {
                    return Err((
                        "ERR_OUT_OF_RANGE",
                        format!("watch tree exceeds maximum depth ({MAX_WATCH_DEPTH})"),
                    ));
                }
                stack.push((entry_path, rel, depth + 1));
            }
        }
    }
    Ok(map)
}

#[cfg(not(target_arch = "wasm32"))]
fn take_initial_snapshot(
    path: &Path,
    recursive: bool,
) -> std::result::Result<WatchTargetSnap, (&'static str, String)> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|err| map_watch_io_error("watch path", err))?;
    if meta.is_dir() {
        let map = scan_dir_snapshot(path, recursive)?;
        Ok(WatchTargetSnap::Dir(map))
    } else {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned();
        Ok(WatchTargetSnap::File {
            name,
            state: Some(WatchFileSnap {
                is_dir: false,
                modified: meta.modified().ok(),
                len: meta.len(),
            }),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn poll_watch_diff(
    state: &mut WatchState,
) -> std::result::Result<Vec<WatchEvent>, (&'static str, String)> {
    if let Some(native) = state.native.as_mut() {
        let native_events = native
            .poll_events()
            .map_err(|e| (fs_error_code_str(&e), e.to_string()))?;
        return Ok(native_events
            .into_iter()
            .map(|ev| WatchEvent {
                event_type: if ev.event_type == "change" {
                    "change"
                } else {
                    "rename"
                },
                filename: ev.filename,
            })
            .collect());
    }
    let mut events = Vec::new();
    let path = state.path.clone();
    let recursive = state.recursive;
    match &mut state.snapshot {
        WatchTargetSnap::File { name, state: prev } => match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                let current = WatchFileSnap {
                    is_dir: meta.is_dir(),
                    modified: meta.modified().ok(),
                    len: meta.len(),
                };
                match prev {
                    None => {
                        events.push(WatchEvent {
                            event_type: "rename",
                            filename: if name.is_empty() {
                                None
                            } else {
                                Some(name.clone())
                            },
                        });
                        *prev = Some(current);
                    }
                    Some(old) if old != &current => {
                        events.push(WatchEvent {
                            event_type: "change",
                            filename: if name.is_empty() {
                                None
                            } else {
                                Some(name.clone())
                            },
                        });
                        *prev = Some(current);
                    }
                    _ => {}
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if prev.is_some() {
                    events.push(WatchEvent {
                        event_type: "rename",
                        filename: if name.is_empty() {
                            None
                        } else {
                            Some(name.clone())
                        },
                    });
                    *prev = None;
                }
            }
            Err(err) => {
                return Err(map_watch_io_error("watch path", err));
            }
        },
        WatchTargetSnap::Dir(old_map) => {
            let new_map = scan_dir_snapshot(&path, recursive)?;
            for (rel, new_snap) in &new_map {
                match old_map.get(rel) {
                    None => events.push(WatchEvent {
                        event_type: "rename",
                        filename: Some(rel.clone()),
                    }),
                    Some(old_snap) if old_snap != new_snap => events.push(WatchEvent {
                        event_type: "change",
                        filename: Some(rel.clone()),
                    }),
                    _ => {}
                }
            }
            for rel in old_map.keys() {
                if !new_map.contains_key(rel) {
                    events.push(WatchEvent {
                        event_type: "rename",
                        filename: Some(rel.clone()),
                    });
                }
            }
            *old_map = new_map;
        }
    }
    Ok(events)
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_op_id(id: f64) -> Option<crate::reactor::OpId> {
    if !id.is_finite() || id < 1.0 || id > MAX_SAFE_INTEGER_F64 || id.fract() != 0.0 {
        return None;
    }
    Some(id as u64)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_watch<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    target_path: String,
    opts_obj: Object<'js>,
    on_event: Function<'js>,
) -> Result<f64> {
    if target_path.is_empty() || target_path.as_bytes().contains(&0) {
        return Err(throw_with_code(
            &ctx,
            None,
            Some("EINVAL"),
            "invalid watch path",
        ));
    }
    let persistent = opts_obj
        .get::<_, Option<bool>>("persistent")?
        .unwrap_or(true);
    let recursive = opts_obj
        .get::<_, Option<bool>>("recursive")?
        .unwrap_or(false);
    let path_buf = lite_fs_check(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Watch,
        &target_path,
        false,
    )?;
    let (native, snapshot) = match FsNativeWatch::start(&path_buf, recursive) {
        Ok(watcher) => (Some(watcher), WatchTargetSnap::Dir(BTreeMap::new())),
        Err(err) if err.code() == FsErrorCode::Unsupported => {
            let snapshot = take_initial_snapshot(&path_buf, recursive)
                .map_err(|(code, msg)| throw_with_code(&ctx, None, Some(code), &msg))?;
            (None, snapshot)
        }
        Err(err) => {
            return Err(throw_with_code(
                &ctx,
                None,
                Some(fs_error_code_str(&err)),
                &err.to_string(),
            ));
        }
    };

    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let counter = Arc::clone(&state.open_watchers);
    loop {
        let cur = counter.load(Ordering::Acquire);
        if cur >= MAX_OPEN_WATCHERS {
            return Err(throw_with_code(
                &ctx,
                Some("Error"),
                Some("EMFILE"),
                &format!("too many open watchers (limit {MAX_OPEN_WATCHERS})"),
            ));
        }
        if counter
            .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            break;
        }
    }
    let slot_guard = WatcherSlotGuard { counter };

    let cancel_state = Arc::new((Mutex::new(false), Condvar::new()));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_state_cb = Arc::clone(&cancel_state);
    let cancel_flag_cb = Arc::clone(&cancel_flag);
    let cancel_handle = crate::reactor::CancelHandle::Custom(Box::new(move || {
        cancel_flag_cb.store(true, Ordering::Release);
        let mut closed = cancel_state_cb.0.lock().unwrap_or_else(|e| e.into_inner());
        *closed = true;
        cancel_state_cb.1.notify_all();
    }));

    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, _promise) = reactor_ref.create_promise(&ctx, !persistent, Some(cancel_handle))?;
    reactor_ref.register_stream(&ctx, op_id, on_event);

    let watch_snap = crate::perm_state::snapshot(&ctx);
    let mut watch_state = WatchState {
        path: path_buf.clone(),
        canonical_path: path_buf,
        recursive,
        snapshot,
        native,
    };
    let spawn_res = std::thread::Builder::new()
        .name(format!("vael-lite-watch-{op_id}"))
        .spawn(move || {
            let _slot = slot_guard;
            let (lock, cv) = &*cancel_state;
            let interval = Duration::from_millis(WATCH_POLL_INTERVAL_MS);
            loop {
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if *guard || cancel_flag.load(Ordering::Acquire) {
                    break;
                }
                let (next_guard, _) = cv
                    .wait_timeout(guard, interval)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
                if *guard || cancel_flag.load(Ordering::Acquire) {
                    break;
                }
                drop(guard);

                // Recheck the watched canonical path against the live
                // engine on every poll: a post-creation revocation
                // closes the watcher with ERR_ACCESS_DENIED instead of
                // leaking events.
                if !watch_snap.fast_path
                    && let Err(denied) = crate::perm_state::check_fs_host_snapshot_checked(
                        &watch_snap,
                        vaeljs_module_policy::permissions::FsVerb::Watch,
                        &watch_state.canonical_path.to_string_lossy(),
                        false,
                        "node:fs",
                        "fsWatchPoll",
                    )
                {
                    let msg = format!("Permission denied: {}", denied.verb.name());
                    let _ = completions.push_stream(
                        op_id,
                        Box::new(move |ctx, cb| {
                            let err = make_coded_error(ctx, None, "ERR_ACCESS_DENIED", &msg)?;
                            let _ = cb.call::<_, Value<'_>>((
                                Value::new_undefined(ctx.clone()),
                                Value::new_undefined(ctx.clone()),
                                err,
                            ))?;
                            Ok(false)
                        }),
                    );
                    break;
                }

                match poll_watch_diff(&mut watch_state) {
                    Ok(events) if !events.is_empty() => {
                        let ok = completions.push_stream(
                            op_id,
                            Box::new(move |ctx, cb| {
                                for ev in events {
                                    let fname = match ev.filename {
                                        Some(s) => {
                                            JsString::from_str(ctx.clone(), &s)?.into_value()
                                        }
                                        None => Value::new_undefined(ctx.clone()),
                                    };
                                    let _ = cb.call::<_, Value<'_>>((
                                        ev.event_type,
                                        fname,
                                        Value::new_undefined(ctx.clone()),
                                    ))?;
                                }
                                Ok(true)
                            }),
                        );
                        if !ok {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err((code, msg)) => {
                        let _ = completions.push_stream(
                            op_id,
                            Box::new(move |ctx, cb| {
                                let err = make_coded_error(ctx, None, code, &msg)?;
                                let _ = cb.call::<_, Value<'_>>((
                                    Value::new_undefined(ctx.clone()),
                                    Value::new_undefined(ctx.clone()),
                                    err,
                                ))?;
                                Ok(false)
                            }),
                        );
                        break;
                    }
                }
            }
        });

    if let Err(err) = spawn_res {
        let _ = reactor_ref.cancel_op(op_id);
        return Err(throw_with_code(
            &ctx,
            None,
            Some("EIO"),
            &format!("failed to start watcher thread: {err}"),
        ));
    }

    Ok(op_id as f64)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_watch_close(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: f64) {
    if let Some(op_id) = parse_op_id(id) {
        let _ = reactor.borrow_mut().cancel_op(op_id);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_watch_ref(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: f64) {
    if let Some(op_id) = parse_op_id(id) {
        reactor.borrow_mut().set_op_unref(op_id, false);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_fs_watch_unref(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: f64) {
    if let Some(op_id) = parse_op_id(id) {
        reactor.borrow_mut().set_op_unref(op_id, true);
    }
}

// ---------------------------------------------------------------------------
// node:child_process streaming spawn
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn child_id_from_f64(id: f64) -> Option<u32> {
    if !id.is_finite() || id < 1.0 {
        return None;
    }
    let truncated = id as u64;
    u32::try_from(truncated).ok()
}

/// Register a stdout/stderr pull that the reader thread completes directly.
///
/// The host worker pool is not used. A buffered chunk is posted immediately;
/// otherwise the reader thread enqueues the completion when bytes, EOF, or
/// overflow arrive.
#[cfg(not(target_arch = "wasm32"))]
fn post_child_read<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    child: &Arc<crate::node_child_spawn::LiveChild>,
    which: u8,
) -> Result<Value<'js>> {
    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, promise) =
        reactor_ref.create_promise(ctx, crate::node_child_spawn::is_unref(child), None)?;
    crate::node_child_spawn::note_op(child, op_id);
    drop(reactor_ref);
    let poster_completions = Arc::clone(&completions);
    let poster_child = Arc::clone(child);
    let poster = Box::new(move |chunk| {
        poster_completions.push_resolve(op_id, Box::new(move |ctx| read_chunk_to_js(ctx, chunk)));
        crate::node_child_spawn::forget_op(&poster_child, op_id);
    });
    if let crate::node_child_spawn::ArmRead::Ready(chunk) =
        crate::node_child_spawn::arm_read(child, which, poster)
    {
        completions.push_resolve(op_id, Box::new(move |ctx| read_chunk_to_js(ctx, chunk)));
        crate::node_child_spawn::forget_op(child, op_id);
    }
    Ok(promise.into_value())
}

/// Register an exit wait that the waiter thread completes directly.
#[cfg(not(target_arch = "wasm32"))]
fn post_child_wait<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    child: &Arc<crate::node_child_spawn::LiveChild>,
) -> Result<Value<'js>> {
    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, promise) =
        reactor_ref.create_promise(ctx, crate::node_child_spawn::is_unref(child), None)?;
    crate::node_child_spawn::note_op(child, op_id);
    drop(reactor_ref);
    let poster_completions = Arc::clone(&completions);
    let poster_child = Arc::clone(child);
    let poster = Box::new(move |waited| {
        poster_completions.push_resolve(op_id, Box::new(move |ctx| wait_result_to_js(ctx, waited)));
        crate::node_child_spawn::forget_op(&poster_child, op_id);
    });
    if let Some(waited) = crate::node_child_spawn::arm_wait(child, poster) {
        completions.push_resolve(op_id, Box::new(move |ctx| wait_result_to_js(ctx, waited)));
        crate::node_child_spawn::forget_op(child, op_id);
    }
    Ok(promise.into_value())
}

/// Runs blocking child work (currently stdin writes) on a dedicated
/// thread that posts its completion directly (NCP-06: a write blocked on
/// a slow child must not pin a shared worker-pool thread other async
/// operations depend on). Writable serializes writes per child, so at
/// most one such thread runs per child at a time.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_child_worker<'js, T: Send + 'static>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    child: &Arc<crate::node_child_spawn::LiveChild>,
    work: impl FnOnce() -> T + Send + 'static,
    to_js: impl for<'a> FnOnce(&Ctx<'a>, T) -> Result<crate::reactor::JsOutcome<'a>> + Send + 'static,
) -> Result<Value<'js>> {
    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, promise) =
        reactor_ref.create_promise(ctx, crate::node_child_spawn::is_unref(child), None)?;
    crate::node_child_spawn::note_op(child, op_id);
    drop(reactor_ref);
    let done_child = Arc::clone(child);
    let spawned = std::thread::Builder::new()
        .name("vael-lite-child-write".to_owned())
        .spawn(move || {
            let output = work();
            completions.push_resolve(op_id, Box::new(move |ctx| to_js(ctx, output)));
            crate::node_child_spawn::forget_op(&done_child, op_id);
        });
    if let Err(err) = spawned {
        let mut reactor_ref = reactor.borrow_mut();
        let _ = reactor_ref.cancel_op(op_id);
        crate::node_child_spawn::forget_op(child, op_id);
        let val = make_error_value(
            ctx,
            None,
            Some("EAGAIN"),
            &format!("failed to spawn child writer thread: {err}"),
        )?;
        return rejected_promise(ctx, val);
    }
    Ok(promise.into_value())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_chunk_to_js<'js>(
    ctx: &Ctx<'js>,
    chunk: crate::node_child_spawn::ReadChunk,
) -> Result<crate::reactor::JsOutcome<'js>> {
    // R3-H2: keep the reservation alive until the `TypedArray` below
    // has been constructed — the charge is released only when this
    // completion closure returns.
    let _reservation = chunk.reservation;
    let obj = Object::new(ctx.clone())?;
    match chunk.bytes {
        Some(bytes) => obj.set("chunk", TypedArray::<u8>::new(ctx.clone(), bytes)?)?,
        None => obj.set("chunk", Value::new_null(ctx.clone()))?,
    }
    obj.set("overflow", chunk.overflow)?;
    Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
}

#[cfg(not(target_arch = "wasm32"))]
fn wait_result_to_js<'js>(
    ctx: &Ctx<'js>,
    waited: crate::node_child_spawn::WaitResult,
) -> Result<crate::reactor::JsOutcome<'js>> {
    let obj = Object::new(ctx.clone())?;
    match waited.status {
        Some(code) => obj.set("status", code)?,
        None => obj.set("status", Value::new_null(ctx.clone()))?,
    }
    match waited.signal {
        Some(sig) => obj.set("signal", sig)?,
        None => obj.set("signal", Value::new_null(ctx.clone()))?,
    }
    match waited.error_code {
        Some(code) => obj.set("errorCode", code)?,
        None => obj.set("errorCode", Value::new_null(ctx.clone()))?,
    }
    match waited.error_message {
        Some(message) => obj.set("errorMessage", message)?,
        None => obj.set("errorMessage", Value::new_null(ctx.clone()))?,
    }
    Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_spawn<'js>(
    ctx: Ctx<'js>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    command: String,
    args: Array<'js>,
    opts_obj: Object<'js>,
) -> Result<Object<'js>> {
    let (args_vec, spawn_opts) = parse_spawn_options(&ctx, args, opts_obj)?;
    let started = {
        let mut guard = table.lock().unwrap_or_else(|err| err.into_inner());
        guard.start(&command, &args_vec, &spawn_opts)
    };
    let obj = Object::new(ctx.clone())?;
    match started {
        Ok(handle) => {
            obj.set("id", handle.id)?;
            obj.set("pid", handle.pid)?;
            obj.set("errorCode", Value::new_null(ctx.clone()))?;
            obj.set("errorMessage", Value::new_null(ctx.clone()))?;
        }
        Err(crate::node_child_spawn::SpawnStartError::Validation(err)) => {
            return Err(throw_core_error(&ctx, err));
        }
        Err(crate::node_child_spawn::SpawnStartError::Failed { code, message }) => {
            obj.set("id", 0)?;
            obj.set("pid", 0)?;
            obj.set("errorCode", code)?;
            obj.set("errorMessage", message)?;
        }
    }
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_read<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    id: f64,
    which: f64,
) -> Result<Value<'js>> {
    let Some(child_id) = child_id_from_f64(id) else {
        return rejected_promise(
            &ctx,
            make_error_value(&ctx, None, Some("ECHILD"), "child process is not running")?,
        );
    };
    let which_u8 = u8::try_from(which as u64).unwrap_or(0);
    let child = table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(child_id);
    let Some(child) = child else {
        let obj = Object::new(ctx.clone())?;
        obj.set("chunk", Value::new_null(ctx.clone()))?;
        obj.set("overflow", false)?;
        let (promise, resolve, _) = Promise::new(&ctx)?;
        let _ = resolve.call::<_, Value<'js>>((obj,))?;
        return Ok(promise.into_value());
    };
    post_child_read(&ctx, reactor, &child, which_u8)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_stdin_write<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    id: f64,
    data: Value<'js>,
) -> Result<Value<'js>> {
    let Some(child_id) = child_id_from_f64(id) else {
        return rejected_promise(
            &ctx,
            make_error_value(&ctx, None, Some("EPIPE"), "child stdin is closed")?,
        );
    };
    let bytes = read_bytes(&ctx, &data, "stdin chunk must be a Uint8Array")?;
    let child = table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(child_id);
    let Some(child) = child else {
        return rejected_promise(
            &ctx,
            make_error_value(&ctx, None, Some("EPIPE"), "child stdin is closed")?,
        );
    };
    // SEC-H4.3/R3-H3: at most one native writer thread per child.
    // Looping `child.stdin._write(...)` against a non-reading child
    // rejects with EAGAIN instead of spawning unbounded OS threads.
    // The RAII guard moves into the worker closure, so `create_promise`
    // or thread-spawn failure still resets `stdin_write_inflight`.
    let Some(stdin_guard) = crate::node_child_spawn::try_acquire_stdin_write(&child) else {
        return rejected_promise(
            &ctx,
            make_error_value(
                &ctx,
                None,
                Some("EAGAIN"),
                "child stdin write already in flight",
            )?,
        );
    };
    let worker = Arc::clone(&child);
    spawn_child_worker(
        &ctx,
        reactor,
        &child,
        move || {
            let _stdin_guard = stdin_guard;
            crate::node_child_spawn::write_stdin(&worker, &bytes)
        },
        |ctx, res| match res {
            Ok(n) => Ok(crate::reactor::JsOutcome::Resolve(Value::new_int(
                ctx.clone(),
                i32::try_from(n).unwrap_or(i32::MAX),
            ))),
            Err(_) => {
                let val =
                    make_error_value(ctx, None, Some("EPIPE"), "failed to write child stdin")?;
                Ok(crate::reactor::JsOutcome::Reject(val))
            }
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_stdin_close(table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>, id: f64) {
    let Some(child_id) = child_id_from_f64(id) else {
        return;
    };
    if let Some(child) = table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(child_id)
    {
        crate::node_child_spawn::close_stdin(&child);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_wait<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    id: f64,
) -> Result<Value<'js>> {
    let Some(child_id) = child_id_from_f64(id) else {
        return rejected_promise(
            &ctx,
            make_error_value(&ctx, None, Some("ECHILD"), "child process is not running")?,
        );
    };
    let child = table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(child_id);
    let Some(child) = child else {
        return rejected_promise(
            &ctx,
            make_error_value(&ctx, None, Some("ECHILD"), "child process is not running")?,
        );
    };
    post_child_wait(&ctx, reactor, &child)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_kill<'js>(
    ctx: &Ctx<'js>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    id: f64,
    signal: Option<Value<'js>>,
) -> Result<bool> {
    let Some(child_id) = child_id_from_f64(id) else {
        return Ok(false);
    };
    let signal = signal
        .as_ref()
        .and_then(|value| value.as_string().and_then(|text| text.to_string().ok()));
    table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .kill(child_id, signal.as_deref())
        .map_err(|code| {
            // Sec M1-residual: never echo an unbounded attacker string;
            // signals longer than 16 bytes get a static message without
            // copying/formatting the input.
            let message = match signal.as_deref() {
                Some(sig) if sig.len() <= 16 => format!("Unknown signal: {sig}"),
                _ => "Unknown signal".to_owned(),
            };
            throw_with_code(ctx, Some("TypeError"), Some(code), &message)
        })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_release(table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>, id: f64) {
    let Some(child_id) = child_id_from_f64(id) else {
        return;
    };
    table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .release(child_id);
}

#[cfg(not(target_arch = "wasm32"))]
fn host_child_set_ref(
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    id: f64,
    unref: bool,
) {
    let Some(child_id) = child_id_from_f64(id) else {
        return;
    };
    let child = table
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(child_id);
    let Some(child) = child else {
        return;
    };
    crate::node_child_spawn::set_unref(&child, unref);
    let ids = crate::node_child_spawn::op_ids(&child);
    let mut reactor_ref = reactor.borrow_mut();
    for op_id in ids {
        reactor_ref.set_op_unref(op_id, unref);
    }
}

// ---------------------------------------------------------------------------
// node:child_process.execFile async host binding
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn host_child_exec_file_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    table: &Arc<Mutex<crate::node_child_spawn::LiteChildTable>>,
    command: String,
    args: Array<'js>,
    opts_obj: Object<'js>,
) -> Result<Value<'js>> {
    let (args_vec, spawn_opts) = parse_spawn_options(&ctx, args, opts_obj)?;
    // NCP-05: run the (potentially long-lived) child on a dedicated
    // thread that posts its completion, NOT on the shared worker pool —
    // a fan-out of `execFile` calls previously pinned every pool worker
    // for the children's lifetimes and starved fs/DNS/crypto completions.
    // In-flight execFile operations are capped with streaming children.
    // SEC-H4.2/R3-H2+H3: the RAII slot guard moves into the worker
    // thread (any failure drops it and releases the slot), and readers
    // charge ACTUAL retained bytes against the ONE shared 64 MiB
    // `total_buffered` counter. The buffer reservation moves into the
    // CompletionQueue closure, staying charged until the JS callback
    // has consumed and converted the output.
    let (exec_guard, budget) = {
        let guard = table.lock().unwrap_or_else(|err| err.into_inner());
        match guard.try_acquire_exec_slot() {
            Some(slot) => (slot, guard.total_budget()),
            None => {
                let val = make_error_value(&ctx, None, Some("EMFILE"), "too many child processes")?;
                return rejected_promise(&ctx, val);
            }
        }
    };
    let mut reactor_ref = reactor.borrow_mut();
    let completions = reactor_ref.completions_handle();
    let (op_id, promise) = reactor_ref.create_promise(&ctx, false, None)?;
    drop(reactor_ref);
    let spawned = std::thread::Builder::new()
        .name("vael-lite-execfile".to_owned())
        .spawn(move || {
            let _exec_guard = exec_guard;
            let (outcome, reservation): (
                std::result::Result<SpawnOutput, NodeCoreError>,
                ChildBufferReservation,
            ) = match spawn_sync_with_budget(&command, &args_vec, &spawn_opts, Some(&budget)) {
                Ok((out, reservation)) => (Ok(out), reservation),
                Err(err) => (Err(err), ChildBufferReservation::empty()),
            };
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let _reservation = reservation;
                    match spawn_outcome_to_js(ctx, outcome)? {
                        Ok(obj) => Ok(crate::reactor::JsOutcome::Resolve(obj.into_value())),
                        Err(err) => core_error_outcome(ctx, err),
                    }
                }),
            );
        });
    if let Err(err) = spawned {
        // The closure (and its slot guard) was dropped by the failed
        // spawn, releasing the slot exactly once.
        let mut reactor_ref = reactor.borrow_mut();
        let _ = reactor_ref.cancel_op(op_id);
        let val = make_error_value(
            &ctx,
            None,
            Some("EAGAIN"),
            &format!("failed to spawn execFile thread: {err}"),
        )?;
        return rejected_promise(&ctx, val);
    }
    Ok(promise.into_value())
}

// ---------------------------------------------------------------------------
// node:crypto async host bindings
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn host_crypto_asymmetric_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    operation: String,
    options: String,
    key: Value<'js>,
    data: Value<'js>,
    extra: Value<'js>,
) -> Result<Value<'js>> {
    use vaeljs_node_core::crypto_asymmetric::run;
    catch_to_rejected_promise(&ctx, |ctx| {
        let pending_bytes = asymmetric_input_size(ctx, &operation, &options, &key, &data, &extra)?;
        let reservation = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?
            .crypto_async_budget
            .reserve(pending_bytes)
            .ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_CRYPTO_BUSY"),
                    "too much asynchronous crypto work is pending",
                )
            })?;
        let key = copy_asymmetric_input(ctx, &key)?;
        let data = copy_asymmetric_input(ctx, &data)?;
        let extra = copy_asymmetric_input(ctx, &extra)?;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let _reservation = reservation;
                run(&operation, &options, &key, &data, &extra)
            },
            |ctx, result| match result {
                Ok(out) => {
                    let envelope = Object::new(ctx.clone())?;
                    envelope.set_prototype(None)?;
                    envelope.set("bytes", TypedArray::<u8>::new_copy(ctx.clone(), &out)?)?;
                    Ok(crate::reactor::JsOutcome::Resolve(envelope.into_value()))
                }
                Err(err) => Ok(crate::reactor::JsOutcome::Reject(make_error_value(
                    ctx,
                    None,
                    Some(err.code()),
                    &err.to_string(),
                )?)),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_crypto_pbkdf2_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    password: Value<'js>,
    salt: Value<'js>,
    iterations: u32,
    keylen: usize,
    digest: String,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let alg = HashAlgorithm::parse(&digest).ok_or_else(|| {
            throw_with_code(
                ctx,
                Some("TypeError"),
                Some("ERR_CRYPTO_INVALID_DIGEST"),
                "Invalid digest",
            )
        })?;
        let pw_bytes = Zeroizing::new(read_bytes(ctx, &password, "password must be a Uint8Array")?);
        let salt_bytes = Zeroizing::new(read_bytes(ctx, &salt, "salt must be a Uint8Array")?);
        if keylen == 0 {
            let (promise, resolve, _) = Promise::new(ctx)?;
            let empty = TypedArray::<u8>::new(ctx.clone(), Vec::new())?;
            let _ = resolve.call::<_, Value<'js>>((empty,))?;
            return Ok(promise.into_value());
        }
        let charge = pw_bytes
            .len()
            .saturating_add(salt_bytes.len())
            .saturating_add(keylen);
        let pending_bytes = (iterations as usize).saturating_mul(32).max(charge);
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reservation = state
            .crypto_async_budget
            .reserve_kdf(pending_bytes)
            .ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_CRYPTO_BUSY"),
                    "too much asynchronous crypto work is pending",
                )
            })?;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let _reservation = reservation;
                core_pbkdf2_zeroizing(alg, &pw_bytes, &salt_bytes, iterations, keylen)
                    .map(Zeroizing::new)
            },
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    TypedArray::<u8>::new_copy(ctx.clone(), &out)?.into_value(),
                )),
                Err(e) => {
                    let (kind, code) = match e.code() {
                        vaeljs_node_core::crypto::password::PasswordErrorCode::Range => {
                            (Some("RangeError"), Some("ERR_OUT_OF_RANGE"))
                        }
                        _ => (None, e.code().as_str()),
                    };
                    let val = make_error_value(ctx, kind, code, e.message())?;
                    Ok(crate::reactor::JsOutcome::Reject(val))
                }
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_crypto_scrypt_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() < 6 || args.0.len() > 7 {
            return Err(Exception::throw_type(
                ctx,
                "cryptoScryptAsync expects 6 or 7 arguments",
            ));
        }
        let pw_bytes = Zeroizing::new(read_bytes(
            ctx,
            &args.0[0],
            "password must be a Uint8Array",
        )?);
        let salt_bytes = Zeroizing::new(read_bytes(ctx, &args.0[1], "salt must be a Uint8Array")?);
        let keylen_num = args.0[2]
            .as_number()
            .ok_or_else(|| Exception::throw_type(ctx, "keylen must be a number"))?;
        let keylen_u64 = parse_non_neg_u64(ctx, keylen_num, "keylen")?;
        let keylen_usize = usize::try_from(keylen_u64).unwrap_or(usize::MAX);
        let parse_u32_arg = |val: &Value<'js>, name: &str| -> Result<u32> {
            let num = val
                .as_number()
                .ok_or_else(|| Exception::throw_type(ctx, &format!("{name} must be a number")))?;
            let raw = parse_non_neg_u64(ctx, num, name)?;
            Ok(u32::try_from(raw).unwrap_or(u32::MAX))
        };
        let log_n = parse_u32_arg(&args.0[3], "logN")?;
        let r = parse_u32_arg(&args.0[4], "r")?;
        let p = parse_u32_arg(&args.0[5], "p")?;
        let maxmem_opt = match args.0.get(6) {
            Some(v) => parse_opt_non_neg_u64(ctx, v.clone(), "maxmem")?
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
            None => None,
        };
        let log_n_u8 = u8::try_from(log_n).unwrap_or(u8::MAX);
        // Validate parameters before reserving budget so invalid input
        // always surfaces its parameter error, never ERR_CRYPTO_BUSY.
        let scratch =
            vaeljs_node_core::crypto::scrypt::scrypt_scratch_bytes(log_n_u8, r, p, maxmem_opt)
                .map_err(|e| {
                    let (kind, code) = match e.code() {
                        ScryptErrorCode::Range => (Some("RangeError"), Some("ERR_OUT_OF_RANGE")),
                        ScryptErrorCode::Limit => (Some("RangeError"), e.code().as_str()),
                        _ => (None, e.code().as_str()),
                    };
                    throw_with_code(ctx, kind, code, e.message())
                })?;
        let pending_bytes = scratch
            .saturating_add(pw_bytes.len())
            .saturating_add(salt_bytes.len())
            .saturating_add(keylen_usize);
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reservation = state
            .crypto_async_budget
            .reserve_kdf(pending_bytes)
            .ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_CRYPTO_BUSY"),
                    "too much asynchronous crypto work is pending",
                )
            })?;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let _reservation = reservation;
                core_scrypt_derive(
                    &pw_bytes,
                    &salt_bytes,
                    keylen_usize,
                    log_n_u8,
                    r,
                    p,
                    maxmem_opt,
                )
                .map(Zeroizing::new)
            },
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    TypedArray::<u8>::new_copy(ctx.clone(), &out)?.into_value(),
                )),
                Err(e) => {
                    let (kind, code) = match e.code() {
                        ScryptErrorCode::Range => (Some("RangeError"), Some("ERR_OUT_OF_RANGE")),
                        ScryptErrorCode::Limit => (Some("RangeError"), e.code().as_str()),
                        _ => (None, e.code().as_str()),
                    };
                    let val = make_error_value(ctx, kind, code, e.message())?;
                    Ok(crate::reactor::JsOutcome::Reject(val))
                }
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_crypto_hkdf_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    digest: String,
    ikm: Value<'js>,
    salt: Value<'js>,
    info: Value<'js>,
    keylen: f64,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let alg = HashAlgorithm::parse(&digest).ok_or_else(|| {
            throw_with_code(
                ctx,
                Some("TypeError"),
                Some("ERR_CRYPTO_INVALID_DIGEST"),
                "Invalid digest",
            )
        })?;
        let keylen_u64 = parse_non_neg_u64(ctx, keylen, "keylen")?;
        let keylen_usize = usize::try_from(keylen_u64).unwrap_or(usize::MAX);
        let ikm_bytes = Zeroizing::new(read_bytes(ctx, &ikm, "ikm must be a Uint8Array")?);
        let salt_bytes = Zeroizing::new(read_bytes(ctx, &salt, "salt must be a Uint8Array")?);
        let info_bytes = Zeroizing::new(read_bytes(ctx, &info, "info must be a Uint8Array")?);
        let pending_bytes = ikm_bytes
            .len()
            .checked_add(salt_bytes.len())
            .and_then(|n| n.checked_add(info_bytes.len()))
            .ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_CRYPTO_BUSY"),
                    "too much asynchronous crypto work is pending",
                )
            })?;
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reservation = state
            .crypto_async_budget
            .reserve(pending_bytes)
            .ok_or_else(|| {
                throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_CRYPTO_BUSY"),
                    "too much asynchronous crypto work is pending",
                )
            })?;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let _reservation = reservation;
                core_hkdf(alg, &ikm_bytes, &salt_bytes, &info_bytes, keylen_usize)
                    .map(Zeroizing::new)
            },
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    TypedArray::<u8>::new_copy(ctx.clone(), &out)?.into_value(),
                )),
                Err(e) => {
                    let (kind, code) = match e.code() {
                        HkdfErrorCode::Range => (Some("RangeError"), Some("ERR_OUT_OF_RANGE")),
                        HkdfErrorCode::Limit => (Some("RangeError"), e.code().as_str()),
                        _ => (None, e.code().as_str()),
                    };
                    let val = make_error_value(ctx, kind, code, e.message())?;
                    Ok(crate::reactor::JsOutcome::Reject(val))
                }
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_crypto_random_bytes_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    size: usize,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reservation = state.crypto_async_budget.reserve(size).ok_or_else(|| {
            throw_with_code(
                ctx,
                Some("RangeError"),
                Some("ERR_CRYPTO_BUSY"),
                "too much asynchronous crypto work is pending",
            )
        })?;
        spawn_node_async(
            ctx,
            reactor,
            move || {
                let _reservation = reservation;
                random_bytes(size).map(Zeroizing::new)
            },
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    TypedArray::<u8>::new_copy(ctx.clone(), &out)?.into_value(),
                )),
                Err(err) => {
                    let kind = match err.code() {
                        EnvelopeErrorCode::Limit => Some("RangeError"),
                        _ => None,
                    };
                    let val =
                        make_error_value(ctx, kind, Some(err.code().as_str()), &err.to_string())?;
                    Ok(crate::reactor::JsOutcome::Reject(val))
                }
            },
        )
    })
}

// ---------------------------------------------------------------------------
// node:zlib async host bindings
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn zlib_compress_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    data: Value<'js>,
    level: Opt<Value<'js>>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
    op: ZlibCompressFn,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let opts = CompressOptions {
            level: parse_zlib_level(ctx, level)?,
            window_bits: parse_zlib_opt_u32(ctx, window_bits, "windowBits")?,
            dictionary: parse_zlib_dictionary(ctx, dictionary)?,
            max_output: parse_zlib_max_output(ctx, max_output)?,
        };
        let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
        spawn_node_async(
            ctx,
            reactor,
            move || op(&bytes, opts),
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    TypedArray::<u8>::new(ctx.clone(), out)?.into_value(),
                )),
                Err(err) => core_error_outcome(ctx, err),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn zlib_decompress_async<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    data: Value<'js>,
    max_output: Opt<Value<'js>>,
    window_bits: Opt<Value<'js>>,
    dictionary: Opt<Value<'js>>,
    op: ZlibDecompressFn,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let opts = InflateOptions {
            max_output: parse_zlib_max_output(ctx, max_output)?,
            window_bits: parse_zlib_opt_u32(ctx, window_bits, "windowBits")?,
            dictionary: parse_zlib_dictionary(ctx, dictionary)?,
        };
        let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
        spawn_node_async(
            ctx,
            reactor,
            move || op(&bytes, opts),
            |ctx, res| match res {
                Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                    zlib_decompress_envelope(ctx, out)?.into_value(),
                )),
                Err(err) => core_error_outcome(ctx, err),
            },
        )
    })
}

// ---------------------------------------------------------------------------
// node:timers & node:timers/promises host bindings
// ---------------------------------------------------------------------------

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
fn host_timer_schedule<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    delay_ms: f64,
    is_repeat: bool,
    callback: Function<'js>,
) -> Result<f64> {
    let ms = if !delay_ms.is_finite() || delay_ms <= 0.0 {
        0.0
    } else {
        delay_ms.min(2_147_483_647.0)
    };
    let repeat_ms = if is_repeat {
        Some((ms as u64).max(1))
    } else {
        None
    };
    reactor
        .borrow_mut()
        .schedule_timer_repeat(&ctx, ms, repeat_ms, callback, false)
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
fn host_timer_immediate<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    callback: Function<'js>,
) -> Result<f64> {
    reactor
        .borrow_mut()
        .schedule_immediate(&ctx, callback, false)
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
fn host_timer_cancel(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: Value<'_>) {
    let num = if let Some(n) = id.as_number() {
        Some(n)
    } else if let Some(s) = id.as_string() {
        s.to_string()
            .ok()
            .and_then(|text| text.trim().parse::<f64>().ok())
    } else {
        None
    };
    if let Some(num) = num {
        reactor.borrow_mut().cancel_timer(num);
    }
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
fn host_timer_ref(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: f64) {
    reactor.borrow_mut().set_timer_unref(id, false);
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
fn host_timer_unref(reactor: &Rc<RefCell<crate::reactor::HostReactor>>, id: f64) {
    reactor.borrow_mut().set_timer_unref(id, true);
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_LITE_WEB_FETCH_ACTIVE_JOBS: usize = 32;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_LITE_WEB_FETCH_QUEUED_JOBS: usize = 64;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_OPEN_LITE_WEB_FETCH_STREAMS: usize = 64;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const WEB_FETCH_CHUNK_BYTES: usize = 64 * 1024;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_LITE_WEB_FETCH_NATIVE_BYTES: usize = crate::reactor::MAX_COMPLETION_QUEUE_BYTES;

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct LiteFetchMemoryBudget {
    completions: Arc<crate::reactor::CompletionQueue>,
    cap_bytes: usize,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl FetchMemoryBudget for LiteFetchMemoryBudget {
    fn try_reserve(&self, bytes: usize) -> bool {
        self.completions.try_reserve_budget(bytes, self.cap_bytes)
    }

    fn release(&self, bytes: usize) {
        self.completions.release_budget(bytes);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct QueuedLiteFetchPayload {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    redirect: RedirectPolicy,
    _reservation: crate::reactor::ByteReservation,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct PendingLiteStart {
    op_id: u64,
    cancel: FetchCancelToken,
    cancel_hook_id: Option<u64>,
    payload: Mutex<Option<QueuedLiteFetchPayload>>,
    aborted: AtomicBool,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl PendingLiteStart {
    fn abort(&self, completions: &crate::reactor::CompletionQueue) {
        self.aborted.store(true, Ordering::Release);
        if let Some(hook_id) = self.cancel_hook_id {
            completions.unregister_cancel_hook(hook_id);
        }
        self.cancel.cancel();
        let _ = self
            .payload
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct OpenLiteStream {
    cancel: FetchCancelToken,
    cancel_hook_id: Option<u64>,
    deadline: Instant,
    deadline_timer_id: Mutex<Option<u64>>,
    reader: Mutex<Option<FetchBodyReader>>,
    aborted: AtomicBool,
    reading: AtomicBool,
    current_read_op: Mutex<Option<u64>>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl OpenLiteStream {
    fn disarm_deadline_timer(&self, completions: &crate::reactor::CompletionQueue) {
        if let Some(timer_id) = self
            .deadline_timer_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            completions.cancel_deadline_callback(timer_id);
        }
    }

    fn abort(&self, completions: &crate::reactor::CompletionQueue) -> Option<u64> {
        self.aborted.store(true, Ordering::Release);
        if let Some(hook_id) = self.cancel_hook_id {
            completions.unregister_cancel_hook(hook_id);
        }
        self.disarm_deadline_timer(completions);
        self.cancel.cancel();
        if let Ok(mut guard) = self.reader.try_lock() {
            *guard = None;
        }
        self.current_read_op
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn is_expired_at(&self, now: Instant) -> bool {
        now >= self.deadline
            || self
                .reader
                .try_lock()
                .ok()
                .is_some_and(|g| g.as_ref().is_some_and(FetchBodyReader::is_expired))
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for OpenLiteStream {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Default)]
struct LiteWebFetchTables {
    starts: HashMap<u32, Arc<PendingLiteStart>>,
    streams: HashMap<u32, Arc<OpenLiteStream>>,
}

#[cfg(all(test, feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiteReadRaceStage {
    AfterReadBeforeClaim,
    AfterClaimBeforeAbortCheck,
}

#[cfg(all(test, feature = "vael-fetch", not(target_arch = "wasm32")))]
type LiteReadRaceHook = (LiteReadRaceStage, Box<dyn FnOnce() + Send>);

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
pub(crate) struct WebFetchLiteState {
    fetch_limit: usize,
    // Never acquired during `shutdown()`; serializes lazy worker pool initialization
    // so `register_cancel_hook` can safely run without holding `self.pool`.
    pool_init: Mutex<()>,
    pool: Mutex<Option<crate::reactor::WorkerPool>>,
    pool_closed: AtomicBool,
    active_jobs: AtomicUsize,
    queued_jobs: AtomicUsize,
    tables: Mutex<LiteWebFetchTables>,
    #[cfg(test)]
    stream_deadline_override_ms: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    read_race_hook: Mutex<Option<LiteReadRaceHook>>,
    #[cfg(test)]
    start_handoff_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiteWebFetchStats {
    pub(crate) active_jobs: usize,
    pub(crate) queued_jobs: usize,
    pub(crate) open_streams: usize,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct LiteQueuedJobGuard {
    state: Arc<WebFetchLiteState>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for LiteQueuedJobGuard {
    fn drop(&mut self) {
        self.state.queued_jobs.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct LiteActiveJobGuard {
    state: Arc<WebFetchLiteState>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for LiteActiveJobGuard {
    fn drop(&mut self) {
        self.state.active_jobs.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct LiteReadingGuard {
    stream: Arc<OpenLiteStream>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for LiteReadingGuard {
    fn drop(&mut self) {
        self.stream.reading.store(false, Ordering::Release);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct CancelHookGuard<'a> {
    completions: &'a crate::reactor::CompletionQueue,
    hook_id: Option<u64>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for CancelHookGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.hook_id.take() {
            self.completions.unregister_cancel_hook(id);
        }
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn string_pair_retained_bytes(pairs: &[(String, String)], vec_cap: usize) -> Option<usize> {
    let mut total = vec_cap.checked_mul(std::mem::size_of::<(String, String)>())?;
    for (k, v) in pairs {
        total = total.checked_add(k.capacity())?.checked_add(v.capacity())?;
    }
    Some(total)
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn shrink_chunk_to_fit(mut chunk: Vec<u8>) -> Vec<u8> {
    if chunk.capacity() > chunk.len() {
        chunk = chunk.into_boxed_slice().into_vec();
    }
    chunk
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn define_own_data_prop<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    name: &str,
    value: Value<'js>,
) -> Result<()> {
    let c_key = std::ffi::CString::new(name).map_err(|_| rquickjs::Error::Unknown)?;
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: `raw` is the live JSContext for `ctx`; `obj` and `value` are valid
    // JSValues tied to `'js`; `JS_DefinePropertyValueStr` takes ownership of the
    // duplicated value reference and defines an own data property without invoking
    // inherited prototype setters.
    let rc = unsafe {
        qjs::JS_DefinePropertyValueStr(
            raw,
            obj.as_raw(),
            c_key.as_ptr(),
            qjs::JS_DupValue(raw, value.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn define_own_array_elem<'js>(
    ctx: &Ctx<'js>,
    arr: &Array<'js>,
    idx: u32,
    value: Value<'js>,
) -> Result<()> {
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: `raw` is the live JSContext for `ctx`; `arr` and `value` are valid
    // JSValues tied to `'js`; `JS_DefinePropertyValueUint32` takes ownership of the
    // duplicated value reference and defines an own indexed element without
    // triggering inherited `Array.prototype` accessors.
    let rc = unsafe {
        qjs::JS_DefinePropertyValueUint32(
            raw,
            arr.as_raw(),
            idx,
            qjs::JS_DupValue(raw, value.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl WebFetchLiteState {
    #[cfg(test)]
    pub(crate) fn new_for_test(memory_limit: Option<usize>) -> Arc<Self> {
        Self::new(memory_limit)
    }

    fn new(memory_limit: Option<usize>) -> Arc<Self> {
        Arc::new(Self {
            fetch_limit: memory_limit.map_or(MAX_LITE_WEB_FETCH_NATIVE_BYTES, |m| {
                m.min(MAX_LITE_WEB_FETCH_NATIVE_BYTES)
            }),
            pool_init: Mutex::new(()),
            pool: Mutex::new(None),
            pool_closed: AtomicBool::new(false),
            active_jobs: AtomicUsize::new(0),
            queued_jobs: AtomicUsize::new(0),
            tables: Mutex::new(LiteWebFetchTables::default()),
            #[cfg(test)]
            stream_deadline_override_ms: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            read_race_hook: Mutex::new(None),
            #[cfg(test)]
            start_handoff_hook: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_stream_deadline_override_for_test(&self, ms: u64) {
        self.stream_deadline_override_ms
            .store(ms, Ordering::Release);
    }

    fn effective_timeout(&self) -> Duration {
        #[cfg(test)]
        {
            let override_ms = self.stream_deadline_override_ms.load(Ordering::Acquire);
            if override_ms > 0 {
                return Duration::from_millis(override_ms);
            }
        }
        DEFAULT_TIMEOUT
    }

    #[cfg(test)]
    pub(crate) fn set_read_race_hook_for_test(
        &self,
        stage: LiteReadRaceStage,
        hook: Box<dyn FnOnce() + Send>,
    ) {
        *self
            .read_race_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((stage, hook));
    }

    #[cfg(test)]
    fn run_read_race_hook_for_test(&self, stage: LiteReadRaceStage) {
        let hook = {
            let mut guard = self
                .read_race_hook
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|(s, _)| *s == stage) {
                guard.take().map(|(_, h)| h)
            } else {
                None
            }
        };
        if let Some(h) = hook {
            h();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_start_handoff_hook_for_test(&self, hook: Box<dyn FnOnce() + Send>) {
        *self
            .start_handoff_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    #[cfg(test)]
    fn run_start_handoff_hook_for_test(&self) {
        let hook = self
            .start_handoff_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = hook {
            h();
        }
    }

    #[cfg(test)]
    pub(crate) fn expire_all_streams_and_abort_for_test(
        &self,
        completions: &crate::reactor::CompletionQueue,
    ) {
        let streams: Vec<Arc<OpenLiteStream>> = {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            tables.streams.drain().map(|(_, s)| s).collect()
        };
        for stream in streams {
            if let Some(op_id) = stream.abort(completions) {
                enqueue_aborted_read_op(completions, op_id, "Fetch request was aborted");
            }
        }
    }

    fn shutdown(&self, completions: &crate::reactor::CompletionQueue) {
        self.pool_closed.store(true, Ordering::Release);
        if let Some(mut pool) = self.pool.lock().unwrap_or_else(|e| e.into_inner()).take() {
            pool.shutdown();
        }
        let (starts, streams): (Vec<Arc<PendingLiteStart>>, Vec<Arc<OpenLiteStream>>) = {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            (
                tables.starts.drain().map(|(_, s)| s).collect(),
                tables.streams.drain().map(|(_, s)| s).collect(),
            )
        };
        for start in starts {
            start.abort(completions);
        }
        for stream in streams {
            if let Some(op_id) = stream.abort(completions) {
                enqueue_aborted_read_op(completions, op_id, "Fetch request was aborted");
            }
        }
    }

    fn reap_expired_locked(
        tables: &mut LiteWebFetchTables,
        now: Instant,
    ) -> Vec<Arc<OpenLiteStream>> {
        let expired_ids: Vec<u32> = tables
            .streams
            .iter()
            .filter_map(|(&id, stream)| stream.is_expired_at(now).then_some(id))
            .collect();
        expired_ids
            .into_iter()
            .filter_map(|id| tables.streams.remove(&id))
            .collect()
    }

    fn reap_expired_streams(&self, completions: &crate::reactor::CompletionQueue) -> Vec<u64> {
        let now = Instant::now();
        let expired = {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            Self::reap_expired_locked(&mut tables, now)
        };
        let mut aborted_ops = Vec::new();
        for stream in expired {
            if let Some(op_id) = stream.abort(completions) {
                aborted_ops.push(op_id);
            }
        }
        aborted_ops
    }

    fn submit_job(
        self: &Arc<Self>,
        completions: &Arc<crate::reactor::CompletionQueue>,
        job: Box<dyn FnOnce(LiteQueuedJobGuard) + Send>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError> {
        self.submit_job_inner(
            completions,
            job,
            #[cfg(test)]
            None,
            #[cfg(test)]
            None,
        )
    }

    fn submit_job_inner(
        self: &Arc<Self>,
        completions: &Arc<crate::reactor::CompletionQueue>,
        job: Box<dyn FnOnce(LiteQueuedJobGuard) + Send>,
        #[cfg(test)] pre_lock_hook: Option<Box<dyn FnOnce() + Send>>,
        #[cfg(test)] pre_register_hook: Option<Box<dyn FnOnce() + Send>>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError> {
        if self.pool_closed.load(Ordering::Acquire) || completions.is_cancelled() {
            return Err(crate::reactor::WorkerDispatchError::Closed);
        }

        let need_init = self
            .pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none();
        #[cfg(test)]
        let mut pre_lock_hook = pre_lock_hook;
        #[cfg(test)]
        let mut pre_register_hook = pre_register_hook;
        if need_init {
            #[cfg(test)]
            if let Some(hook) = pre_lock_hook.take() {
                hook();
            }
            let _init_guard = self.pool_init.lock().unwrap_or_else(|e| e.into_inner());
            if self.pool_closed.load(Ordering::Acquire) || completions.is_cancelled() {
                return Err(crate::reactor::WorkerDispatchError::Closed);
            }
            let still_none = self
                .pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none();
            if still_none {
                let pool = crate::reactor::WorkerPool::spawn_named(
                    "vael-lite-fetch",
                    MAX_LITE_WEB_FETCH_ACTIVE_JOBS,
                    MAX_LITE_WEB_FETCH_QUEUED_JOBS,
                )
                .map_err(|_| crate::reactor::WorkerDispatchError::Closed)?;
                #[cfg(test)]
                if let Some(hook) = pre_register_hook.take() {
                    hook();
                }
                // Register teardown hook strictly BEFORE publishing `pool` to `self.pool`
                // and WITHOUT holding `self.pool` so an already-cancelled queue firing the
                // hook synchronously cannot re-enter `self.pool` and self-deadlock.
                let state_weak = Arc::downgrade(self);
                let comp_weak = Arc::downgrade(completions);
                let registered = completions.register_cancel_hook(Arc::new(move || {
                    if let (Some(st), Some(comp)) = (state_weak.upgrade(), comp_weak.upgrade()) {
                        st.shutdown(&comp);
                    }
                }));
                let Some(hook_id) = registered else {
                    drop(pool);
                    self.shutdown(completions);
                    return Err(crate::reactor::WorkerDispatchError::Closed);
                };
                let mut pool_guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                if self.pool_closed.load(Ordering::Acquire) || completions.is_cancelled() {
                    drop(pool_guard);
                    completions.unregister_cancel_hook(hook_id);
                    drop(pool);
                    self.shutdown(completions);
                    return Err(crate::reactor::WorkerDispatchError::Closed);
                }
                *pool_guard = Some(pool);
            }
        }
        #[cfg(test)]
        drop((pre_lock_hook, pre_register_hook));

        let pool_guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if self.pool_closed.load(Ordering::Acquire) || completions.is_cancelled() {
            return Err(crate::reactor::WorkerDispatchError::Closed);
        }
        self.queued_jobs.fetch_add(1, Ordering::AcqRel);
        let qguard = LiteQueuedJobGuard {
            state: Arc::clone(self),
        };
        let Some(pool) = pool_guard.as_ref() else {
            drop(qguard);
            return Err(crate::reactor::WorkerDispatchError::Closed);
        };
        pool.submit(Box::new(move || job(qguard)))
    }

    #[cfg(test)]
    pub(crate) fn submit_noop_for_test(
        self: &Arc<Self>,
        completions: &Arc<crate::reactor::CompletionQueue>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError> {
        self.submit_job_inner(completions, Box::new(|_qguard| {}), None, None)
    }

    #[cfg(test)]
    pub(crate) fn submit_noop_with_pre_lock_hook_for_test(
        self: &Arc<Self>,
        completions: &Arc<crate::reactor::CompletionQueue>,
        pre_lock_hook: Box<dyn FnOnce() + Send>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError> {
        self.submit_job_inner(
            completions,
            Box::new(|_qguard| {}),
            Some(pre_lock_hook),
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn submit_noop_with_pre_register_hook_for_test(
        self: &Arc<Self>,
        completions: &Arc<crate::reactor::CompletionQueue>,
        pre_register_hook: Box<dyn FnOnce() + Send>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError> {
        self.submit_job_inner(
            completions,
            Box::new(|_qguard| {}),
            None,
            Some(pre_register_hook),
        )
    }

    #[cfg(test)]
    pub(crate) fn insert_expired_dummy_stream_for_test(&self, request_id: u32) {
        let entry = Arc::new(OpenLiteStream {
            cancel: FetchCancelToken::new(),
            cancel_hook_id: None,
            deadline: Instant::now() - Duration::from_secs(1),
            deadline_timer_id: Mutex::new(None),
            reader: Mutex::new(None),
            aborted: AtomicBool::new(false),
            reading: AtomicBool::new(false),
            current_read_op: Mutex::new(None),
        });
        self.tables
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .streams
            .insert(request_id, entry);
    }

    #[cfg(test)]
    pub(crate) fn insert_expired_stream_with_pending_op_for_test(
        &self,
        request_id: u32,
        op_id: u64,
    ) {
        let entry = Arc::new(OpenLiteStream {
            cancel: FetchCancelToken::new(),
            cancel_hook_id: None,
            deadline: Instant::now() - Duration::from_secs(1),
            deadline_timer_id: Mutex::new(None),
            reader: Mutex::new(None),
            aborted: AtomicBool::new(false),
            reading: AtomicBool::new(true),
            current_read_op: Mutex::new(Some(op_id)),
        });
        self.tables
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .streams
            .insert(request_id, entry);
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> LiteWebFetchStats {
        LiteWebFetchStats {
            active_jobs: self.active_jobs.load(Ordering::Acquire),
            queued_jobs: self.queued_jobs.load(Ordering::Acquire),
            open_streams: self
                .tables
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .streams
                .len(),
        }
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Clone)]
pub(crate) struct LiteWebFetchTracker {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) state: Arc<WebFetchLiteState>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
unsafe impl<'js> rquickjs::JsLifetime<'js> for LiteWebFetchTracker {
    type Changed<'to> = LiteWebFetchTracker;
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[allow(clippy::too_many_arguments)]
fn host_web_fetch_start<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    web_fetch: &Arc<WebFetchLiteState>,
    url_val: Value<'js>,
    method_val: Value<'js>,
    headers: Array<'js>,
    body: Value<'js>,
    redirect_val: Value<'js>,
    request_id: u32,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let deadline = Instant::now() + web_fetch.effective_timeout();
        if let Some(vael_state) = ctx.userdata::<crate::vael::VaelState>()
            && vael_state.in_virtual_fs
        {
            let err = make_error_value(
                ctx,
                Some("TypeError"),
                None,
                "fetch is not available in this build",
            )?;
            return rejected_promise(ctx, err);
        }

        let url = match crate::native::js_string_to_bounded_utf8(
            ctx,
            &url_val,
            vaeljs_node_core::url::MAX_URL_BYTES,
        ) {
            Ok(s) => s,
            Err(_) => {
                let err =
                    make_error_value(ctx, Some("TypeError"), None, "invalid or oversized URL")?;
                return rejected_promise(ctx, err);
            }
        };
        let method = match crate::native::js_string_to_bounded_utf8(ctx, &method_val, 64) {
            Ok(s) => s,
            Err(_) => {
                let err = make_error_value(ctx, Some("TypeError"), None, "invalid HTTP method")?;
                return rejected_promise(ctx, err);
            }
        };
        let redirect = match crate::native::js_string_to_bounded_utf8(ctx, &redirect_val, 16) {
            Ok(s) => s,
            Err(_) => {
                let err = make_error_value(ctx, Some("TypeError"), None, "Invalid redirect mode")?;
                return rejected_promise(ctx, err);
            }
        };

        let redirect_policy = match redirect.as_str() {
            "follow" => RedirectPolicy::Follow,
            "manual" => RedirectPolicy::Manual,
            "error" => RedirectPolicy::Error,
            _ => {
                let err = make_error_value(ctx, Some("TypeError"), None, "Invalid redirect mode")?;
                return rejected_promise(ctx, err);
            }
        };

        let hdr_count = array_length(ctx, &headers)?;
        if hdr_count > MAX_REQUEST_HEADERS {
            let err = make_error_value(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                &format!("too many request headers (limit {MAX_REQUEST_HEADERS})"),
            )?;
            return rejected_promise(ctx, err);
        }
        let mut header_pairs = Vec::with_capacity(hdr_count);
        let mut header_bytes = 0usize;
        for idx in 0..hdr_count {
            let index = u32::try_from(idx).unwrap_or(u32::MAX);
            let item = own_array_element(
                ctx,
                &headers,
                index,
                "header entries must be plain array elements",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "invalid header tuple"))?;
            let Some(pair) = item.as_array() else {
                let err = make_error_value(ctx, Some("TypeError"), None, "invalid header tuple")?;
                return rejected_promise(ctx, err);
            };
            let n_val = own_array_element(
                ctx,
                pair,
                0,
                "header entry key must be a plain array element",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "invalid header tuple"))?;
            let v_val = own_array_element(
                ctx,
                pair,
                1,
                "header entry value must be a plain array element",
            )?
            .ok_or_else(|| Exception::throw_type(ctx, "invalid header tuple"))?;
            let remaining = MAX_REQUEST_HEADER_BYTES.saturating_sub(header_bytes);
            let Ok(name) = crate::native::js_string_to_bounded_utf8(ctx, &n_val, remaining) else {
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "request headers exceed maximum byte limit",
                )?;
                return rejected_promise(ctx, err);
            };
            header_bytes = header_bytes.saturating_add(name.len());
            let remaining = MAX_REQUEST_HEADER_BYTES.saturating_sub(header_bytes);
            let Ok(val) = crate::native::js_string_to_bounded_utf8(ctx, &v_val, remaining) else {
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "request headers exceed maximum byte limit",
                )?;
                return rejected_promise(ctx, err);
            };
            header_bytes = header_bytes.saturating_add(val.len());
            header_pairs.push((name, val));
        }

        let mut reactor_ref = reactor.borrow_mut();
        if !reactor_ref.allow_host_workers() {
            let err = make_error_value(
                ctx,
                Some("TypeError"),
                None,
                "fetch is not available in this build",
            )?;
            return rejected_promise(ctx, err);
        }
        let completions = reactor_ref.completions_handle();
        let reaped_ops = web_fetch.reap_expired_streams(&completions);
        cancel_aborted_read_ops(ctx, &mut reactor_ref, reaped_ops)?;

        let Some(header_retained) =
            string_pair_retained_bytes(&header_pairs, header_pairs.capacity())
        else {
            let err = make_error_value(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                "request headers exceed maximum byte limit",
            )?;
            return rejected_promise(ctx, err);
        };
        let req_meta_bytes = url
            .capacity()
            .checked_add(method.capacity())
            .and_then(|n| n.checked_add(header_retained))
            .ok_or_else(|| Exception::throw_range(ctx, "request size overflow"))?;

        let (fetch_body, req_reservation) = if body.is_null() || body.is_undefined() {
            match completions.reserve_bytes_with_cap(req_meta_bytes, web_fetch.fetch_limit) {
                Ok(res) => (None, res),
                Err(crate::reactor::ReserveFailure::QueueFull) => {
                    let err = make_error_value(
                        ctx,
                        Some("RangeError"),
                        Some("ERR_OUT_OF_RANGE"),
                        "fetch native memory budget exceeded",
                    )?;
                    return rejected_promise(ctx, err);
                }
                Err(crate::reactor::ReserveFailure::Closed) => {
                    let err =
                        make_error_value(ctx, Some("TypeError"), None, "runtime is shutting down")?;
                    return rejected_promise(ctx, err);
                }
            }
        } else {
            type BodyResResult = std::result::Result<
                (Option<Vec<u8>>, crate::reactor::ByteReservation),
                (&'static str, &'static str),
            >;
            let reserved: Result<BodyResResult> = with_uint8_array_bytes_non_shared(
                ctx,
                &body,
                "body must be a Uint8Array",
                |slice| {
                    if slice.len() > MAX_REQUEST_BODY_BYTES {
                        return Ok(Err((
                            "RangeError",
                            "request body exceeds maximum byte limit",
                        )));
                    }
                    let Some(total_bytes) = req_meta_bytes.checked_add(slice.len()) else {
                        return Ok(Err(("RangeError", "request size overflow")));
                    };
                    let resv = match completions
                        .reserve_bytes_with_cap(total_bytes, web_fetch.fetch_limit)
                    {
                        Ok(r) => r,
                        Err(crate::reactor::ReserveFailure::QueueFull) => {
                            return Ok(Err(("RangeError", "fetch native memory budget exceeded")));
                        }
                        Err(crate::reactor::ReserveFailure::Closed) => {
                            return Ok(Err(("TypeError", "runtime is shutting down")));
                        }
                    };
                    let mut out = Vec::new();
                    if out.try_reserve_exact(slice.len()).is_err() {
                        return Ok(Err(("RangeError", "request body allocation failed")));
                    }
                    out.extend_from_slice(slice);
                    Ok(Ok((Some(out), resv)))
                },
            );
            match reserved? {
                Ok(pair) => pair,
                Err((kind, msg)) => {
                    let err = make_error_value(ctx, Some(kind), None, msg)?;
                    return rejected_promise(ctx, err);
                }
            }
        };

        {
            let tables = web_fetch.tables.lock().unwrap_or_else(|e| e.into_inner());
            if tables.streams.len() >= MAX_OPEN_LITE_WEB_FETCH_STREAMS {
                drop(tables);
                drop(req_reservation);
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "too many open fetch streams",
                )?;
                return rejected_promise(ctx, err);
            }
            if tables.starts.len()
                >= MAX_LITE_WEB_FETCH_ACTIVE_JOBS + MAX_LITE_WEB_FETCH_QUEUED_JOBS
            {
                drop(tables);
                drop(req_reservation);
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "too many active fetch requests",
                )?;
                return rejected_promise(ctx, err);
            }
            if tables.streams.contains_key(&request_id) || tables.starts.contains_key(&request_id) {
                drop(tables);
                drop(req_reservation);
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "duplicate fetch request id",
                )?;
                return rejected_promise(ctx, err);
            }
        }

        let cancel_token = FetchCancelToken::new();
        let hook_token = cancel_token.clone();
        let Some(cancel_hook_id) = completions.register_cancel_hook(Arc::new(move || {
            hook_token.cancel();
        })) else {
            drop(req_reservation);
            let err = make_error_value(ctx, Some("TypeError"), None, "runtime is shutting down")?;
            return rejected_promise(ctx, err);
        };
        let mut hook_guard = CancelHookGuard {
            completions: &completions,
            hook_id: Some(cancel_hook_id),
        };

        let op_cancel_token = cancel_token.clone();
        let (op_id, promise) = reactor_ref.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Custom(Box::new(move || {
                op_cancel_token.cancel();
            }))),
        )?;

        let registered_hook_id = hook_guard.hook_id;
        let entry = Arc::new(PendingLiteStart {
            op_id,
            cancel: cancel_token,
            cancel_hook_id: registered_hook_id,
            payload: Mutex::new(Some(QueuedLiteFetchPayload {
                url,
                method,
                headers: header_pairs,
                body: fetch_body,
                redirect: redirect_policy,
                _reservation: req_reservation,
            })),
            aborted: AtomicBool::new(false),
        });
        {
            let mut tables = web_fetch.tables.lock().unwrap_or_else(|e| e.into_inner());
            if tables.streams.contains_key(&request_id) || tables.starts.contains_key(&request_id) {
                drop(tables);
                let _ = reactor_ref.cancel_op(op_id);
                let err = make_error_value(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "duplicate fetch request id",
                )?;
                return rejected_promise(ctx, err);
            }
            tables.starts.insert(request_id, Arc::clone(&entry));
            hook_guard.hook_id = None;
        }

        let worker_wf = Arc::clone(web_fetch);
        let worker_entry = Arc::clone(&entry);
        let worker_completions = Arc::clone(&completions);
        let job = Box::new(move |qguard: LiteQueuedJobGuard| {
            worker_wf.active_jobs.fetch_add(1, Ordering::AcqRel);
            drop(qguard);
            let _active = LiteActiveJobGuard {
                state: Arc::clone(&worker_wf),
            };

            if worker_entry.aborted.load(Ordering::Acquire) || worker_entry.cancel.is_cancelled() {
                worker_wf
                    .tables
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .starts
                    .remove(&request_id);
                worker_entry.abort(&worker_completions);
                return;
            }
            let Some(payload) = worker_entry
                .payload
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            else {
                worker_wf
                    .tables
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .starts
                    .remove(&request_id);
                worker_entry.abort(&worker_completions);
                return;
            };

            let QueuedLiteFetchPayload {
                url,
                method,
                headers,
                body,
                redirect,
                _reservation,
            } = payload;
            let opts = FetchOptions {
                method,
                headers,
                body: match body {
                    Some(bytes) => FetchBody::Bytes(bytes),
                    None => FetchBody::None,
                },
                max_redirects: 20,
                max_response_bytes: MAX_LITE_WEB_FETCH_NATIVE_BYTES,
                allow_private_ips: true,
                redirect,
                ..Default::default()
            };
            let memory_budget: Arc<dyn FetchMemoryBudget> = Arc::new(LiteFetchMemoryBudget {
                completions: Arc::clone(&worker_completions),
                cap_bytes: worker_wf.fetch_limit,
            });
            let res = fetch_stream_open_with_budget(
                &url,
                &opts,
                deadline,
                &worker_entry.cancel,
                Some(memory_budget),
            );
            drop(opts);
            drop(_reservation);

            match res {
                Ok(mut stream_resp) => {
                    stream_resp.status_text.shrink_to_fit();
                    stream_resp.url.shrink_to_fit();
                    stream_resp.headers.shrink_to_fit();
                    for (k, v) in &mut stream_resp.headers {
                        k.shrink_to_fit();
                        v.shrink_to_fit();
                    }
                    let hdr_bytes = string_pair_retained_bytes(
                        &stream_resp.headers,
                        stream_resp.headers.capacity(),
                    )
                    .and_then(|n| n.checked_add(stream_resp.status_text.capacity()))
                    .and_then(|n| n.checked_add(stream_resp.url.capacity()))
                    .unwrap_or(usize::MAX);
                    let hdr_res = match worker_completions
                        .reserve_bytes_with_cap(hdr_bytes, worker_wf.fetch_limit)
                    {
                        Ok(r) => r,
                        Err(crate::reactor::ReserveFailure::QueueFull) => {
                            let still_registered = worker_wf
                                .tables
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .starts
                                .remove(&request_id);
                            if let Some(hook_id) = worker_entry.cancel_hook_id {
                                worker_completions.unregister_cancel_hook(hook_id);
                            }
                            drop(stream_resp);
                            if still_registered.is_some()
                                && !worker_entry.aborted.load(Ordering::Acquire)
                                && !worker_entry.cancel.is_cancelled()
                            {
                                worker_completions.push_resolve(
                                    op_id,
                                    Box::new(|ctx| {
                                        let val = make_error_value(
                                            ctx,
                                            Some("RangeError"),
                                            Some("ERR_OUT_OF_RANGE"),
                                            "fetch completion queue byte budget exceeded",
                                        )?;
                                        Ok(crate::reactor::JsOutcome::Reject(val))
                                    }),
                                );
                            }
                            return;
                        }
                        Err(crate::reactor::ReserveFailure::Closed) => {
                            let _ = worker_wf
                                .tables
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .starts
                                .remove(&request_id);
                            if let Some(hook_id) = worker_entry.cancel_hook_id {
                                worker_completions.unregister_cancel_hook(hook_id);
                            }
                            drop(stream_resp);
                            return;
                        }
                    };

                    let status = stream_resp.status;
                    let status_text = stream_resp.status_text;
                    let final_url = stream_resp.url;
                    let redirected = stream_resp.redirected;
                    let resp_headers = stream_resp.headers;
                    let body_reader = stream_resp.body;

                    // Atomically transition `request_id` from `starts` to `streams` under
                    // ONE lock after budget reservation so cancellation never misses both maps.
                    enum HandoffOutcome {
                        Cancelled,
                        TooManyStreams(Arc<OpenLiteStream>),
                        EmptyBody,
                        NoBody,
                        Active(Arc<OpenLiteStream>),
                    }
                    #[cfg(test)]
                    worker_wf.run_start_handoff_hook_for_test();
                    let (expired, outcome) = {
                        let mut tables = worker_wf.tables.lock().unwrap_or_else(|e| e.into_inner());
                        let expired =
                            WebFetchLiteState::reap_expired_locked(&mut tables, Instant::now());
                        let still_pending = tables.starts.remove(&request_id);
                        let aborted = still_pending.is_none()
                            || worker_entry.aborted.load(Ordering::Acquire)
                            || worker_entry.cancel.is_cancelled()
                            || worker_wf.pool_closed.load(Ordering::Acquire)
                            || worker_completions.is_cancelled();
                        let outcome = if aborted {
                            drop(body_reader);
                            HandoffOutcome::Cancelled
                        } else if let Some(reader) = body_reader {
                            if reader.is_eof() {
                                // Immediate EOF (e.g. Content-Length: 0): drop reader now
                                // so zero stream slots or deadline timers are allocated.
                                drop(reader);
                                HandoffOutcome::EmptyBody
                            } else {
                                let stream_entry = Arc::new(OpenLiteStream {
                                    cancel: worker_entry.cancel.clone(),
                                    cancel_hook_id: worker_entry.cancel_hook_id,
                                    deadline,
                                    deadline_timer_id: Mutex::new(None),
                                    reader: Mutex::new(Some(reader)),
                                    aborted: AtomicBool::new(false),
                                    reading: AtomicBool::new(false),
                                    current_read_op: Mutex::new(None),
                                });
                                if tables.streams.len() >= MAX_OPEN_LITE_WEB_FETCH_STREAMS {
                                    HandoffOutcome::TooManyStreams(stream_entry)
                                } else {
                                    tables.streams.insert(request_id, Arc::clone(&stream_entry));
                                    HandoffOutcome::Active(stream_entry)
                                }
                            }
                        } else {
                            HandoffOutcome::NoBody
                        };
                        (expired, outcome)
                    };
                    for exp in expired {
                        if let Some(reaped_op_id) = exp.abort(&worker_completions) {
                            enqueue_aborted_read_op(
                                &worker_completions,
                                reaped_op_id,
                                "Fetch request timed out",
                            );
                        }
                    }

                    let (body_id, empty_body) = match outcome {
                        HandoffOutcome::Cancelled => {
                            if let Some(hook_id) = worker_entry.cancel_hook_id {
                                worker_completions.unregister_cancel_hook(hook_id);
                            }
                            drop(hdr_res);
                            return;
                        }
                        HandoffOutcome::TooManyStreams(stream_entry) => {
                            drop(hdr_res);
                            let _ = stream_entry.abort(&worker_completions);
                            worker_completions.push_resolve(
                                op_id,
                                Box::new(|ctx| {
                                    let val = make_error_value(
                                        ctx,
                                        Some("RangeError"),
                                        Some("ERR_OUT_OF_RANGE"),
                                        "too many open fetch streams",
                                    )?;
                                    Ok(crate::reactor::JsOutcome::Reject(val))
                                }),
                            );
                            return;
                        }
                        HandoffOutcome::EmptyBody => {
                            if let Some(hook_id) = worker_entry.cancel_hook_id {
                                worker_completions.unregister_cancel_hook(hook_id);
                            }
                            (None, true)
                        }
                        HandoffOutcome::NoBody => {
                            if let Some(hook_id) = worker_entry.cancel_hook_id {
                                worker_completions.unregister_cancel_hook(hook_id);
                            }
                            (None, false)
                        }
                        HandoffOutcome::Active(stream_entry) => {
                            // Register unrefed reactor deadline reaper AFTER releasing `tables`
                            // lock so synchronous immediate invocation on cancelled queues never
                            // re-enters `tables` on the same thread.
                            let reaper_wf = Arc::downgrade(&worker_wf);
                            let reaper_stream = Arc::downgrade(&stream_entry);
                            let reaper_comp = Arc::downgrade(&worker_completions);
                            let timer_id = worker_completions.register_deadline_callback(
                                deadline,
                                Box::new(move || {
                                    let (Some(wf), Some(stream_arc), Some(comp)) = (
                                        reaper_wf.upgrade(),
                                        reaper_stream.upgrade(),
                                        reaper_comp.upgrade(),
                                    ) else {
                                        return;
                                    };
                                    let removed = {
                                        let mut tables =
                                            wf.tables.lock().unwrap_or_else(|e| e.into_inner());
                                        let is_same = tables
                                            .streams
                                            .get(&request_id)
                                            .is_some_and(|entry| Arc::ptr_eq(entry, &stream_arc));
                                        if is_same {
                                            tables.streams.remove(&request_id)
                                        } else {
                                            None
                                        }
                                    };
                                    if let Some(expired) = removed
                                        && let Some(reaped_op_id) = expired.abort(&comp)
                                    {
                                        enqueue_aborted_read_op(
                                            &comp,
                                            reaped_op_id,
                                            "Fetch request timed out",
                                        );
                                    }
                                }),
                            );
                            if let Some(tid) = timer_id {
                                *stream_entry
                                    .deadline_timer_id
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()) = Some(tid);
                                if stream_entry.aborted.load(Ordering::Acquire) {
                                    stream_entry.disarm_deadline_timer(&worker_completions);
                                }
                            }
                            (Some(request_id), false)
                        }
                    };

                    worker_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            let _hold = hdr_res;
                            let obj = Object::new(ctx.clone())?;
                            set_null_proto(ctx, &obj)?;
                            define_own_data_prop(
                                ctx,
                                &obj,
                                "status",
                                Value::new_float(ctx.clone(), f64::from(status)),
                            )?;
                            define_own_data_prop(
                                ctx,
                                &obj,
                                "statusText",
                                rquickjs::String::from_str(ctx.clone(), &status_text)?.into_value(),
                            )?;
                            define_own_data_prop(
                                ctx,
                                &obj,
                                "url",
                                rquickjs::String::from_str(ctx.clone(), &final_url)?.into_value(),
                            )?;
                            define_own_data_prop(
                                ctx,
                                &obj,
                                "redirected",
                                Value::new_bool(ctx.clone(), redirected),
                            )?;
                            let hdrs = Array::new(ctx.clone())?;
                            for (idx, (name, value)) in resp_headers.into_iter().enumerate() {
                                let idx_u32 = u32::try_from(idx).unwrap_or(u32::MAX);
                                let pair = Array::new(ctx.clone())?;
                                let name_val =
                                    rquickjs::String::from_str(ctx.clone(), &name)?.into_value();
                                let value_val =
                                    rquickjs::String::from_str(ctx.clone(), &value)?.into_value();
                                define_own_array_elem(ctx, &pair, 0, name_val)?;
                                define_own_array_elem(ctx, &pair, 1, value_val)?;
                                define_own_array_elem(ctx, &hdrs, idx_u32, pair.into_value())?;
                            }
                            define_own_data_prop(ctx, &obj, "headers", hdrs.into_value())?;
                            let body_id_val = match body_id {
                                Some(id) => Value::new_float(ctx.clone(), f64::from(id)),
                                None => Value::new_null(ctx.clone()),
                            };
                            define_own_data_prop(ctx, &obj, "bodyId", body_id_val)?;
                            define_own_data_prop(
                                ctx,
                                &obj,
                                "emptyBody",
                                Value::new_bool(ctx.clone(), empty_body),
                            )?;
                            Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
                        }),
                    );
                }
                Err(err) => {
                    let still_registered = worker_wf
                        .tables
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .starts
                        .remove(&request_id);
                    if let Some(hook_id) = worker_entry.cancel_hook_id {
                        worker_completions.unregister_cancel_hook(hook_id);
                    }
                    if still_registered.is_none()
                        || worker_entry.aborted.load(Ordering::Acquire)
                        || worker_entry.cancel.is_cancelled()
                    {
                        return;
                    }
                    let msg = match err {
                        FetchError::Cancelled => "Fetch request was aborted".to_owned(),
                        other => other.to_string(),
                    };
                    worker_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            let val = make_error_value(ctx, Some("TypeError"), None, &msg)?;
                            Ok(crate::reactor::JsOutcome::Reject(val))
                        }),
                    );
                }
            }
        });

        if let Err(err) = web_fetch.submit_job(&completions, job) {
            {
                let mut tables = web_fetch.tables.lock().unwrap_or_else(|e| e.into_inner());
                tables.starts.remove(&request_id);
            }
            entry.abort(&completions);
            let _ = reactor_ref.cancel_op(op_id);
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let val = make_error_value(ctx, Some("TypeError"), None, msg)?;
            return rejected_promise(ctx, val);
        }

        Ok(promise.into_value())
    })
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn enqueue_aborted_read_op(
    completions: &crate::reactor::CompletionQueue,
    op_id: u64,
    message: &'static str,
) {
    completions.push_resolve(
        op_id,
        Box::new(move |ctx| {
            let val = make_error_value(ctx, Some("TypeError"), None, message)?;
            Ok(crate::reactor::JsOutcome::Reject(val))
        }),
    );
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn cancel_aborted_read_ops<'js>(
    ctx: &Ctx<'js>,
    reactor: &mut crate::reactor::HostReactor,
    op_ids: Vec<u64>,
) -> Result<()> {
    for op_id in op_ids {
        if let Some(pending) = reactor.cancel_op(op_id) {
            let err = make_error_value(ctx, Some("TypeError"), None, "Fetch request timed out")?;
            let reject = pending.reject.restore(ctx)?;
            let _ = reject.call::<_, Value<'js>>((err,));
        }
    }
    Ok(())
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn push_web_fetch_read_outcome(
    completions: &crate::reactor::CompletionQueue,
    op_id: u64,
    chunk: Vec<u8>,
    eof: bool,
    hold: Option<crate::reactor::ByteReservation>,
) {
    completions.push_resolve(
        op_id,
        Box::new(move |ctx| {
            let _hold = hold;
            let out = Object::new(ctx.clone())?;
            set_null_proto(ctx, &out)?;
            let chunk_val = if chunk.is_empty() {
                Value::new_null(ctx.clone())
            } else {
                TypedArray::<u8>::new(ctx.clone(), chunk)?.into_value()
            };
            define_own_data_prop(ctx, &out, "chunk", chunk_val)?;
            define_own_data_prop(ctx, &out, "done", Value::new_bool(ctx.clone(), eof))?;
            Ok(crate::reactor::JsOutcome::Resolve(out.into_value()))
        }),
    );
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn host_web_fetch_read<'js>(
    ctx: Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    web_fetch: &Arc<WebFetchLiteState>,
    body_id: u32,
) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let mut reactor_ref = reactor.borrow_mut();
        let completions = reactor_ref.completions_handle();
        let reaped_ops = web_fetch.reap_expired_streams(&completions);
        cancel_aborted_read_ops(ctx, &mut reactor_ref, reaped_ops)?;

        let stream = {
            let tables = web_fetch.tables.lock().unwrap_or_else(|e| e.into_inner());
            tables.streams.get(&body_id).cloned()
        };
        let Some(stream) = stream else {
            let err = make_error_value(ctx, Some("TypeError"), None, "Fetch request was aborted")?;
            return rejected_promise(ctx, err);
        };
        if stream.aborted.load(Ordering::Acquire) || stream.cancel.is_cancelled() {
            let err = make_error_value(ctx, Some("TypeError"), None, "Fetch request was aborted")?;
            return rejected_promise(ctx, err);
        }
        if stream.reading.swap(true, Ordering::AcqRel) {
            let err = make_error_value(
                ctx,
                Some("TypeError"),
                None,
                "fetch body stream read already in progress",
            )?;
            return rejected_promise(ctx, err);
        }
        let reading_guard = LiteReadingGuard {
            stream: Arc::clone(&stream),
        };

        let cancel_handle = stream.cancel.clone();
        let (op_id, promise) = reactor_ref.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Custom(Box::new(move || {
                cancel_handle.cancel();
            }))),
        )?;
        {
            *stream
                .current_read_op
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(op_id);
        }

        let worker_wf = Arc::clone(web_fetch);
        let worker_stream = Arc::clone(&stream);
        let worker_completions = Arc::clone(&completions);
        let job = Box::new(move |qguard: LiteQueuedJobGuard| {
            worker_wf.active_jobs.fetch_add(1, Ordering::AcqRel);
            drop(qguard);
            let _active = LiteActiveJobGuard {
                state: Arc::clone(&worker_wf),
            };
            // Release `reading_guard` strictly *before* pushing any JS completion into
            // `worker_completions`: otherwise JS can wake, receive the resolved chunk,
            // and invoke the next `reader.read()` before this worker thread returns and drops
            // its locals (`stream.reading` still true -> spurious "read already in progress").
            let mut reading_guard = Some(reading_guard);

            if worker_stream.aborted.load(Ordering::Acquire) || worker_stream.cancel.is_cancelled()
            {
                let _ = worker_wf
                    .tables
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .streams
                    .remove(&body_id);
                let claimed_op = worker_stream.abort(&worker_completions);
                drop(reading_guard.take());
                if let Some(claimed_op) = claimed_op {
                    enqueue_aborted_read_op(
                        &worker_completions,
                        claimed_op,
                        "Fetch request was aborted",
                    );
                }
                return;
            }

            let res = {
                let mut reader_guard = worker_stream
                    .reader
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let Some(reader) = reader_guard.as_mut() else {
                    drop(reader_guard);
                    let _ = worker_wf
                        .tables
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .streams
                        .remove(&body_id);
                    let claimed_op = worker_stream.abort(&worker_completions);
                    drop(reading_guard.take());
                    if let Some(claimed_op) = claimed_op {
                        enqueue_aborted_read_op(
                            &worker_completions,
                            claimed_op,
                            "Fetch request was aborted",
                        );
                    }
                    return;
                };
                let r = reader.read_chunk(WEB_FETCH_CHUNK_BYTES);
                match &r {
                    Ok((_, true)) | Err(_) => {
                        *reader_guard = None;
                    }
                    Ok((_, false)) => {}
                }
                r
            };

            #[cfg(test)]
            worker_wf.run_read_race_hook_for_test(LiteReadRaceStage::AfterReadBeforeClaim);

            // Single-owner settlement: whoever takes `Some(op_id)` out of
            // `current_read_op` owns settling that op on `worker_completions`.
            let claimed_op = worker_stream
                .current_read_op
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let Some(claimed_op) = claimed_op else {
                let _ = worker_wf
                    .tables
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .streams
                    .remove(&body_id);
                let _ = worker_stream.abort(&worker_completions);
                return;
            };

            #[cfg(test)]
            worker_wf.run_read_race_hook_for_test(LiteReadRaceStage::AfterClaimBeforeAbortCheck);

            if worker_stream.aborted.load(Ordering::Acquire) || worker_stream.cancel.is_cancelled()
            {
                let _ = worker_wf
                    .tables
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .streams
                    .remove(&body_id);
                let _ = worker_stream.abort(&worker_completions);
                drop(reading_guard.take());
                enqueue_aborted_read_op(
                    &worker_completions,
                    claimed_op,
                    "Fetch request was aborted",
                );
                return;
            }

            match res {
                Ok((chunk, eof)) => {
                    let chunk = shrink_chunk_to_fit(chunk);
                    if eof {
                        let _ = worker_wf
                            .tables
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .streams
                            .remove(&body_id);
                        if let Some(hook_id) = worker_stream.cancel_hook_id {
                            worker_completions.unregister_cancel_hook(hook_id);
                        }
                        worker_stream.disarm_deadline_timer(&worker_completions);
                    }
                    let cap = chunk.capacity();
                    let resv_res = if cap > 0 {
                        Some(worker_completions.reserve_bytes_with_cap(cap, worker_wf.fetch_limit))
                    } else {
                        None
                    };
                    match resv_res.transpose() {
                        Ok(chunk_res) => {
                            drop(reading_guard.take());
                            push_web_fetch_read_outcome(
                                &worker_completions,
                                claimed_op,
                                chunk,
                                eof,
                                chunk_res,
                            );
                        }
                        Err(crate::reactor::ReserveFailure::QueueFull) => {
                            drop(chunk);
                            let _ = worker_wf
                                .tables
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .streams
                                .remove(&body_id);
                            let _ = worker_stream.abort(&worker_completions);
                            drop(reading_guard.take());
                            worker_completions.push_resolve(
                                claimed_op,
                                Box::new(|ctx| {
                                    let val = make_error_value(
                                        ctx,
                                        Some("RangeError"),
                                        Some("ERR_OUT_OF_RANGE"),
                                        "fetch completion queue byte budget exceeded",
                                    )?;
                                    Ok(crate::reactor::JsOutcome::Reject(val))
                                }),
                            );
                        }
                        Err(crate::reactor::ReserveFailure::Closed) => {
                            drop(chunk);
                            let _ = worker_wf
                                .tables
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .streams
                                .remove(&body_id);
                            let _ = worker_stream.abort(&worker_completions);
                        }
                    }
                }
                Err(err) => {
                    let _ = worker_wf
                        .tables
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .streams
                        .remove(&body_id);
                    let _ = worker_stream.abort(&worker_completions);
                    let msg = match err {
                        FetchError::Cancelled => "Fetch request was aborted".to_owned(),
                        other => other.to_string(),
                    };
                    drop(reading_guard.take());
                    worker_completions.push_resolve(
                        claimed_op,
                        Box::new(move |ctx| {
                            let val = make_error_value(ctx, Some("TypeError"), None, &msg)?;
                            Ok(crate::reactor::JsOutcome::Reject(val))
                        }),
                    );
                }
            }
        });

        if let Err(err) = web_fetch.submit_job(&completions, job) {
            let claimed = stream
                .current_read_op
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let _ = web_fetch
                .tables
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .streams
                .remove(&body_id);
            let _ = stream.abort(&completions);
            if let Some(claimed_op) = claimed {
                let _ = reactor_ref.cancel_op(claimed_op);
            } else {
                let _ = reactor_ref.cancel_op(op_id);
            }
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let val = make_error_value(ctx, Some("TypeError"), None, msg)?;
            return rejected_promise(ctx, val);
        }

        Ok(promise.into_value())
    })
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn host_web_fetch_cancel<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    web_fetch: &Arc<WebFetchLiteState>,
    request_id: u32,
) -> Result<()> {
    let completions = reactor.borrow().completions_handle();
    let (start_entry, stream_entry) = {
        let mut tables = web_fetch.tables.lock().unwrap_or_else(|e| e.into_inner());
        (
            tables.starts.remove(&request_id),
            tables.streams.remove(&request_id),
        )
    };
    if let Some(entry) = start_entry {
        entry.abort(&completions);
        if let Some(pending) = reactor.borrow_mut().cancel_op(entry.op_id) {
            let err = make_error_value(ctx, Some("TypeError"), None, "Fetch request was aborted")?;
            let reject = pending.reject.restore(ctx)?;
            let _ = reject.call::<_, Value<'js>>((err,));
        }
    }
    if let Some(stream) = stream_entry
        && let Some(read_op_id) = stream.abort(&completions)
        && let Some(pending) = reactor.borrow_mut().cancel_op(read_op_id)
    {
        let err = make_error_value(ctx, Some("TypeError"), None, "Fetch request was aborted")?;
        let reject = pending.reject.restore(ctx)?;
        let _ = reject.call::<_, Value<'js>>((err,));
    }
    Ok(())
}

/// Evaluates [`vaeljs_node_core::NODE_COMPAT_CORE_FACTORY_SOURCE`] with QuickJS host
/// bindings and stores the resulting module objects in context userdata.
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
#[allow(clippy::too_many_arguments)]
pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    exit_state: Rc<RefCell<ProcessExitState>>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    stdout: Option<crate::runtime::StdoutSink>,
    stderr: Option<crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    memory_limit: Option<usize>,
    allow_web_crypto: bool,
    blocked_builtins: &[String],
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    ffi_allowed: bool,
    sqlite_memory_only: bool,
    enable_cjs: bool,
    #[cfg(not(target_arch = "wasm32"))] worker_install: Option<
        &crate::worker_threads::WorkerInstall,
    >,
    #[cfg(not(target_arch = "wasm32"))] vm: &Rc<crate::node_vm::VmState>,
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))] stdin_sink: Option<
        vaeljs_builtins::stdio::Stdin,
    >,
) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    let child_table = Arc::new(Mutex::new(
        crate::node_child_spawn::LiteChildTable::default(),
    ));
    let host = Object::new(ctx.clone())?;
    set_null_proto(ctx, &host)?;
    host.set("createRequire", Value::new_undefined(ctx.clone()))?;
    host.set("isV8", false)?;
    // Internal empty nextTick checkpoint accounting (see
    // `crate::runtime::NextTickCheckpointEmptyRuns`): `node_compat.js`
    // calls this Rust-native callback only when a checkpoint job has zero
    // queued ticks (zero user callbacks ran), so the job-budget accounting
    // in `step_job` may exempt that strictly zero-work infrastructure job
    // (bounded per drain). Checkpoints that run user callbacks never call
    // it and are always charged. The callback is only reachable from the
    // factory closure.
    {
        let empty_checkpoint_runs = Rc::new(std::cell::Cell::new(0usize));
        let _ = ctx.store_userdata(crate::runtime::NextTickCheckpointEmptyRuns(Rc::clone(
            &empty_checkpoint_runs,
        )));
        host.set(
            "nextTickCheckpointEmpty",
            Function::new(ctx.clone(), move |_ctx: Ctx<'js>| {
                empty_checkpoint_runs.set(empty_checkpoint_runs.get().saturating_add(1));
            })?,
        )?;
    }
    // `module.syncBuiltinESMExports()` backend (NMOD-05): re-set every
    // evaluated builtin module's named exports from its module object.
    host.set(
        "_runBuiltinSync",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| -> Result<()> {
            run_builtin_sync(&ctx)
        })?,
    )?;
    #[cfg(feature = "typescript")]
    host.set(
        "stripTypeScriptTypes",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, code: String, source_url: String| -> Result<String> {
                let url = url::Url::parse(&source_url)
                    .unwrap_or_else(|_| url::Url::parse("file:///strip.ts").expect("static URL"));
                vaeljs_module_policy::typescript::strip(&url, code).map_err(|message| {
                    if message.contains("Unsupported syntax") {
                        throw_with_code(
                            &ctx,
                            Some("SyntaxError"),
                            Some("ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX"),
                            &message,
                        )
                    } else {
                        throw_with_code(
                            &ctx,
                            Some("SyntaxError"),
                            Some("ERR_INVALID_TYPESCRIPT_SYNTAX"),
                            &message,
                        )
                    }
                })
            },
        )?,
    )?;
    // SEC-M1: pass `blockedBuiltins` BEFORE `factory.call` (matching V8)
    // so `node_compat.js` populates the blocked set that
    // `timers.promises` / `util.promisify.custom` gating reads.
    {
        let blocked_list = rquickjs::Array::new(ctx.clone())?;
        for (index, specifier) in blocked_builtins.iter().enumerate() {
            blocked_list.set(index, rquickjs::String::from_str(ctx.clone(), specifier)?)?;
        }
        host.set("blockedBuiltins", blocked_list)?;
    }
    {
        // Register AsyncLocalStorage capture/restore pairs into the private
        // telemetry promise-hook multiplexer so ALS and vael:trace contexts
        // compose across await in either load order. When the multiplexer
        // does not exist yet (ALS loaded first), queue the pair in a pending
        // holder that the telemetry factory drains at install time.
        //
        // The multiplexer is only created when a telemetry module is
        // imported, so on Lite `node:async_hooks` additionally installs its
        // pre-telemetry `Promise.prototype.then` snapshot fallback (see
        // `js/async_hooks.js`): the fallback alone covers ALS when
        // telemetry is absent and when guest code mutates
        // `Promise.prototype.then`/`constructor`/`Symbol.species`, while
        // the multiplexer covers native `await` continuations (which the
        // `then` patch cannot observe) when telemetry is present.
        let _: rquickjs::Result<()> = (|| {
            let Some(carrier) = crate::runtime::promise_hooks_carrier(ctx) else {
                return Ok(());
            };
            host.set("promiseHooks", carrier.clone())?;
            let factory: Function<'_> = ctx.eval(
                r#"((carrier) => (hooks) => {
                    if (!hooks || typeof hooks.capture !== "function" || typeof hooks.restore !== "function") return;
                    if (carrier && typeof carrier.enqueue === "function") {
                        carrier.enqueue(hooks.capture, hooks.restore, hooks.isActive, hooks.resolve);
                    }
                })"#,
            )?;
            let hook_fn: Function<'_> = factory.call((carrier,))?;
            host.set("asyncContextHook", hook_fn)?;
            Ok(())
        })();
    }
    if let Some(assets) = sea_assets {
        host.set("seaIsSea", Function::new(ctx.clone(), || true)?)?;
        let keys_assets = Arc::clone(&assets);
        host.set(
            "seaGetAssetKeys",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> Result<Array<'js>> {
                let out = Array::new(ctx.clone())?;
                for (index, key) in keys_assets.keys().enumerate() {
                    // R3 (Sec L1): define an own indexed element so a
                    // pre-load `Object.prototype[0]` setter cannot
                    // intercept `seaGetAssetKeys()`.
                    crate::native::define_own_index(
                        &ctx,
                        out.as_object(),
                        index as u32,
                        JsString::from_str(ctx.clone(), key)?.into_value(),
                    )?;
                }
                Ok(out)
            })?,
        )?;
        let length_assets = Arc::clone(&assets);
        host.set(
            "seaGetRawAsset",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, key: String| -> Result<Value<'js>> {
                    match assets.get(&key) {
                        Some(bytes) => Ok(TypedArray::<u8>::new(ctx, bytes.to_vec())?.into_value()),
                        None => Ok(Value::new_null(ctx)),
                    }
                },
            )?,
        )?;
        host.set(
            "seaAssetLength",
            Function::new(ctx.clone(), move |key: String| -> Option<usize> {
                length_assets.byte_len(&key)
            })?,
        )?;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::node_vm::install(ctx, &host, vm)?;
        crate::node_dgram::install(ctx, &host, reactor)?;
        crate::node_net_tls_dns::install(ctx, &host, reactor, memory_limit)?;
        #[cfg(feature = "node-quic")]
        crate::node_quic::install(ctx, &host, reactor)?;
        #[cfg(feature = "node-http2")]
        crate::node_http2::install(ctx, &host, reactor, memory_limit)?;
    }
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    let ffi_enabled = !vaeljs_module_policy::is_builtin_blocked(
        "node:ffi",
        blocked_builtins.iter().map(String::as_str),
    );
    #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
    let ffi_enabled = false;
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    let ffi_runtime = Rc::new(vaeljs_ffi::FfiRuntime::new(ffi_allowed));
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    if ffi_enabled {
        crate::node_ffi::install(ctx, &host, reactor, &ffi_runtime)?;
    }
    #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
    let _ = (ffi_allowed, ffi_enabled);
    #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
    crate::node_sqlite::install(ctx, &host, sqlite_memory_only)?;
    #[cfg(not(all(feature = "node-sqlite", not(target_arch = "wasm32"))))]
    let _ = sqlite_memory_only;
    #[cfg(feature = "vael-test")]
    host.set(
        "nodeTestRegister",
        ctx.eval::<Function<'_>, _>(
            r#"((vael, options) => (name, fn) =>
                vael.getBuiltInModule("vael:test").test(name, fn, options))(
                    Vael, { __proto__: null, [Symbol.for("vael.internal.nodeTestResult")]: true })"#,
        )?,
    )?;
    #[cfg(not(feature = "vael-test"))]
    host.set(
        "nodeTestRegister",
        ctx.eval::<Function<'_>, _>(
            r#"() => { throw new Error("the `vael-test` feature is not enabled in this build"); }"#,
        )?,
    )?;
    let test_state = Rc::clone(&exit_state);
    host.set(
        "nodeTestManaged",
        Function::new(ctx.clone(), move || test_state.borrow().node_test_managed)?,
    )?;
    let test_state = Rc::clone(&exit_state);
    host.set(
        "nodeTestOnEntryDone",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, done: Function<'js>| {
            let mut state = test_state.borrow_mut();
            if !state.node_test_entry_active {
                return false;
            }
            state.node_test_entry_done = Some(Persistent::save(&ctx, done));
            true
        })?,
    )?;
    // NV8-05: JS_ComputeMemoryUsage walks the whole GC heap (O(live
    // objects)); cache the counters for 250 ms so polling callers are
    // O(1) amortized. Values are approximate heap counters, matching
    // the documented Lite behavior.
    type HeapCacheEntry = (std::time::Instant, f64, f64, f64, Option<f64>);
    let heap_cache: Rc<RefCell<Option<HeapCacheEntry>>> = Rc::new(RefCell::new(None));
    let heap_cache_for_fn = Rc::clone(&heap_cache);
    host.set(
        "v8Heap",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            let cached = {
                let guard = heap_cache_for_fn.borrow();
                guard
                    .as_ref()
                    .filter(|(at, ..)| at.elapsed() < std::time::Duration::from_millis(250))
                    .map(|(_, total, used, limit, available)| (*total, *used, *limit, *available))
            };
            let (total_heap_size, used_heap_size, limit, available) = if let Some(values) = cached {
                values
            } else {
                // SAFETY: the context is live and exclusively entered by this native callback.
                let mut usage = std::mem::MaybeUninit::uninit();
                let usage = unsafe {
                    rquickjs::qjs::JS_ComputeMemoryUsage(
                        rquickjs::qjs::JS_GetRuntime(ctx.as_raw().as_ptr()),
                        usage.as_mut_ptr(),
                    );
                    usage.assume_init()
                };
                let limit = memory_limit.map_or(0, crate::runtime::effective_lite_memory_limit);
                let available =
                    (limit != 0).then(|| limit.saturating_sub(usage.malloc_size as usize) as f64);
                let values = (
                    usage.malloc_size as f64,
                    usage.memory_used_size as f64,
                    limit as f64,
                    available,
                );
                *heap_cache_for_fn.borrow_mut() = Some((
                    std::time::Instant::now(),
                    values.0,
                    values.1,
                    values.2,
                    values.3,
                ));
                values
            };
            let result = Object::new(ctx)?;
            result.set("total_heap_size", total_heap_size)?;
            result.set("used_heap_size", used_heap_size)?;
            result.set("heap_size_limit", limit)?;
            if let Some(available) = available {
                result.set("total_available_size", available)?;
            }
            Ok::<_, rquickjs::Error>(result)
        })?,
    )?;
    // NV8-04: bulk UTF-16LE encoding for the Lite node:v8 codec.
    host.set(
        "v8Utf16Encode",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, value: Value<'js>| {
            if !value.is_string() {
                return Err(throw_with_code(
                    &ctx,
                    Some("TypeError"),
                    Some("ERR_INVALID_ARG_TYPE"),
                    "v8Utf16Encode: expected a string",
                ));
            }
            let utf16_len =
                crate::native::js_string_utf16_len(&ctx, &value).ok_or(rquickjs::Error::Unknown)?;
            if utf16_len > 16 * 1024 * 1024 {
                return Err(throw_with_code(
                    &ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "v8Utf16Encode: string exceeds supported limits",
                ));
            }
            let mut length: qjs::size_t = 0;
            let raw_ctx = ctx.as_raw().as_ptr();
            // SAFETY: ctx and value are live for this synchronous callback;
            // JS_ToCStringLenUTF16 returns UTF-16 units valid until freed
            // below with JS_FreeCStringUTF16 (may alias the live string,
            // which is only read here, never modified).
            let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut length, value.as_raw()) };
            if ptr.is_null() {
                return Err(rquickjs::Error::Unknown);
            }
            let unit_len = usize::try_from(length).unwrap_or(usize::MAX);
            let mut bytes = Vec::with_capacity(unit_len.saturating_mul(2));
            if unit_len > 0 {
                // SAFETY: ptr points to `unit_len` initialized u16 units.
                let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
                for unit in units {
                    bytes.extend_from_slice(&unit.to_le_bytes());
                }
            }
            // SAFETY: ptr came from JS_ToCStringLenUTF16 above and has not
            // been freed yet.
            unsafe { qjs::JS_FreeCStringUTF16(raw_ctx, ptr) };
            TypedArray::<u8>::new(ctx, bytes).map_err(|_| rquickjs::Error::Unknown)
        })?,
    )?;
    // NV8-03: trap-free proxy detection for the Lite node:v8 codec.
    host.set(
        "v8IsProxy",
        Function::new(ctx.clone(), move |value: Value<'js>| {
            // SAFETY: value is a live JSValue for this synchronous callback;
            // JS_IsProxy only inspects the object header.
            unsafe { qjs::JS_IsProxy(value.as_raw()) }
        })?,
    )?;
    // R3 H5: trap-free promise/module-namespace detection for the Lite
    // node:v8 codec. `JS_IsPromise` inspects the QuickJS class slot —
    // zero SpeciesConstructor, zero `Promise.prototype.then` calls,
    // zero unhandled-rejection child promises — and the module
    // namespace check compares the native class id, so a forged
    // `Symbol.toStringTag: "Module"` plain object is not rejected and
    // a genuine `import * as ns` namespace is.
    host.set(
        "v8IsPromise",
        Function::new(ctx.clone(), move |value: Value<'js>| {
            value.is_object() && unsafe { qjs::JS_IsPromise(value.as_raw()) }
        })?,
    )?;
    let module_ns_class_id = module_namespace_class_id(ctx)?;
    host.set(
        "v8IsModuleNamespace",
        Function::new(ctx.clone(), move |value: Value<'js>| {
            value.is_object() && quickjs_class_id(&value) == module_ns_class_id
        })?,
    )?;
    host.set(
        "hasTimers",
        cfg!(all(feature = "timers", not(target_arch = "wasm32"))),
    )?;
    host.set("hasFsPromises", cfg!(not(target_arch = "wasm32")))?;
    host.set("hasAsyncZlib", cfg!(not(target_arch = "wasm32")))?;
    host.set("hasAsyncCrypto", cfg!(not(target_arch = "wasm32")))?;
    host.set("hasAsyncChildProcess", cfg!(not(target_arch = "wasm32")))?;
    host.set(
        "webFetchAvailable",
        cfg!(all(feature = "vael-fetch", not(target_arch = "wasm32"))),
    )?;

    host.set("pathInfo", Function::new(ctx.clone(), host_path_info)?)?;
    host.set("pathJoin", Function::new(ctx.clone(), host_path_join)?)?;
    host.set(
        "pathResolve",
        Function::new(ctx.clone(), host_path_resolve)?,
    )?;
    host.set(
        "pathNormalize",
        Function::new(ctx.clone(), host_path_normalize)?,
    )?;
    host.set(
        "pathRelative",
        Function::new(ctx.clone(), host_path_relative)?,
    )?;
    host.set(
        "pathDirname",
        Function::new(ctx.clone(), host_path_dirname)?,
    )?;
    host.set(
        "pathBasename",
        Function::new(ctx.clone(), host_path_basename)?,
    )?;
    host.set(
        "pathExtname",
        Function::new(ctx.clone(), host_path_extname)?,
    )?;
    host.set("pathParse", Function::new(ctx.clone(), host_path_parse)?)?;
    host.set("pathFormat", Function::new(ctx.clone(), host_path_format)?)?;
    host.set(
        "pathIsAbsolute",
        Function::new(ctx.clone(), host_path_is_absolute)?,
    )?;
    host.set(
        "pathMatchesGlob",
        Function::new(ctx.clone(), host_path_matches_glob)?,
    )?;
    host.set(
        "pathToNamespacedPath",
        Function::new(ctx.clone(), host_path_to_namespaced_path)?,
    )?;

    host.set("osInfo", Function::new(ctx.clone(), host_os_info)?)?;
    host.set("osHomedir", Function::new(ctx.clone(), host_os_homedir)?)?;
    host.set("osTmpdir", Function::new(ctx.clone(), host_os_tmpdir)?)?;
    host.set("osHostname", Function::new(ctx.clone(), host_os_hostname)?)?;
    host.set(
        "osAvailableParallelism",
        Function::new(ctx.clone(), host_os_available_parallelism)?,
    )?;
    host.set(
        "navigatorUserAgent",
        concat!("VaelJS/", env!("CARGO_PKG_VERSION")),
    )?;
    host.set("osRelease", Function::new(ctx.clone(), host_os_release)?)?;
    host.set("osDevNull", Function::new(ctx.clone(), host_os_dev_null)?)?;
    host.set("osUserInfo", Function::new(ctx.clone(), host_os_user_info)?)?;
    host.set(
        "osNetworkInterfaces",
        Function::new(ctx.clone(), host_os_network_interfaces)?,
    )?;
    host.set("osCpus", Function::new(ctx.clone(), host_os_cpus)?)?;
    host.set("osTotalmem", Function::new(ctx.clone(), host_os_totalmem)?)?;
    host.set("osFreemem", Function::new(ctx.clone(), host_os_freemem)?)?;
    host.set(
        "osAvailableMemory",
        Function::new(ctx.clone(), host_os_available_memory)?,
    )?;
    host.set("osUptime", Function::new(ctx.clone(), host_os_uptime)?)?;
    host.set("osLoadavg", Function::new(ctx.clone(), host_os_loadavg)?)?;
    host.set("osVersion", Function::new(ctx.clone(), host_os_version)?)?;
    host.set(
        "osGetPriority",
        Function::new(ctx.clone(), host_os_get_priority)?,
    )?;
    host.set(
        "osSetPriority",
        Function::new(ctx.clone(), host_os_set_priority)?,
    )?;

    let info_stdout = stdout.clone();
    let info_stderr = stderr.clone();
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    let info_stdin_terminal = stdin_sink.as_ref().map(|stdin| stdin.is_terminal());
    #[cfg(not(all(feature = "vael-stdio", not(target_arch = "wasm32"))))]
    let info_stdin_terminal: Option<bool> = None;
    host.set(
        "processInfo",
        Function::new(ctx.clone(), move |ctx| {
            host_process_info(
                ctx,
                info_stdout.as_ref(),
                info_stderr.as_ref(),
                force_tty,
                info_stdin_terminal,
            )
        })?,
    )?;
    host.set(
        "processExecPath",
        Function::new(ctx.clone(), host_process_exec_path)?,
    )?;
    let tty_stdout = stdout.clone();
    let tty_stderr = stderr.clone();
    let out_sink_string = stdout.clone();
    let err_sink_string = stderr.clone();
    let out_sink = stdout;
    host.set(
        "processWriteStdout",
        Function::new(ctx.clone(), move |ctx, data| {
            host_process_write_stdout(ctx, out_sink.as_ref(), data)
        })?,
    )?;
    let err_sink = stderr;
    host.set(
        "processWriteStderr",
        Function::new(ctx.clone(), move |ctx, data| {
            host_process_write_stderr(ctx, err_sink.as_ref(), data)
        })?,
    )?;
    host.set(
        "processWriteStdoutString",
        Function::new(ctx.clone(), move |ctx, text: String| {
            host_process_write_stdout_string(ctx, out_sink_string.as_ref(), text)
        })?,
    )?;
    host.set(
        "processWriteStderrString",
        Function::new(ctx.clone(), move |ctx, text: String| {
            host_process_write_stderr_string(ctx, err_sink_string.as_ref(), text)
        })?,
    )?;
    host.set("processCwd", Function::new(ctx.clone(), host_process_cwd)?)?;
    host.set(
        "processChdir",
        Function::new(ctx.clone(), host_process_chdir)?,
    )?;
    host.set(
        "processEnvGet",
        Function::new(ctx.clone(), host_process_env_get)?,
    )?;
    host.set(
        "processEnvGetOne",
        Function::new(ctx.clone(), host_process_env_get_one)?,
    )?;
    host.set(
        "processEnvGate",
        Function::new(ctx.clone(), host_process_env_gate)?,
    )?;
    host.set(
        "processEnvListGate",
        Function::new(ctx.clone(), host_process_env_list_gate)?,
    )?;
    host.set(
        "processEnvSet",
        Function::new(ctx.clone(), host_process_env_set)?,
    )?;
    host.set(
        "processEnvDelete",
        Function::new(ctx.clone(), host_process_env_delete)?,
    )?;
    host.set(
        "processEnvEntries",
        Function::new(ctx.clone(), host_process_env_entries)?,
    )?;
    host.set(
        "processHrtimeNanos",
        Function::new(ctx.clone(), host_process_hrtime_nanos)?,
    )?;
    host.set(
        "processHrtimeMs",
        Function::new(ctx.clone(), host_process_hrtime_millis)?,
    )?;
    // Real host event-loop idle accounting: parked nanoseconds from the
    // reactor completion wait loop (see `CompletionQueue::wait_timeout`).
    // Absent on wasm32 (no reactor), where JS falls back to idle = 0.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let idle_handle = reactor.borrow().event_loop_idle_handle();
        host.set(
            "processEventLoopIdleMs",
            Function::new(ctx.clone(), move || {
                idle_handle.load(Ordering::Relaxed) as f64 / 1_000_000.0
            })?,
        )?;
    }
    host.set(
        "processEpochMs",
        Function::new(ctx.clone(), host_process_epoch_millis)?,
    )?;
    host.set(
        "processGetuid",
        Function::new(ctx.clone(), host_process_getuid)?,
    )?;
    host.set(
        "processGeteuid",
        Function::new(ctx.clone(), host_process_geteuid)?,
    )?;
    host.set(
        "processGetgid",
        Function::new(ctx.clone(), host_process_getgid)?,
    )?;
    host.set(
        "processGetegid",
        Function::new(ctx.clone(), host_process_getegid)?,
    )?;
    host.set(
        "processGetgroups",
        Function::new(ctx.clone(), host_process_getgroups)?,
    )?;
    host.set(
        "processHrtimeParts",
        Function::new(ctx.clone(), host_process_hrtime_parts)?,
    )?;
    host.set(
        "processEnvVersion",
        Function::new(ctx.clone(), host_process_env_version)?,
    )?;
    host.set(
        "processPpid",
        Function::new(ctx.clone(), host_process_ppid)?,
    )?;
    host.set(
        "processUmask",
        Function::new(ctx.clone(), host_process_umask)?,
    )?;
    host.set(
        "processKill",
        Function::new(ctx.clone(), host_process_kill)?,
    )?;
    host.set(
        "processSetuid",
        Function::new(ctx.clone(), host_process_setuid)?,
    )?;
    host.set(
        "processSetuidByName",
        Function::new(ctx.clone(), host_process_setuid_by_name)?,
    )?;
    host.set(
        "processSeteuid",
        Function::new(ctx.clone(), host_process_seteuid)?,
    )?;
    host.set(
        "processSetgid",
        Function::new(ctx.clone(), host_process_setgid)?,
    )?;
    host.set(
        "processSetgidByName",
        Function::new(ctx.clone(), host_process_setgid_by_name)?,
    )?;
    host.set(
        "processSetegid",
        Function::new(ctx.clone(), host_process_setegid)?,
    )?;
    host.set(
        "processSetgroups",
        Function::new(ctx.clone(), host_process_setgroups)?,
    )?;
    host.set(
        "processInitgroups",
        Function::new(ctx.clone(), host_process_initgroups)?,
    )?;
    host.set(
        "processResourceUsage",
        Function::new(ctx.clone(), host_process_resource_usage)?,
    )?;
    host.set("processRss", Function::new(ctx.clone(), host_process_rss)?)?;
    host.set(
        "processThreadCpuUsage",
        Function::new(ctx.clone(), host_process_thread_cpu_usage)?,
    )?;
    host.set(
        "processConstrainedMemory",
        Function::new(ctx.clone(), host_process_constrained_memory)?,
    )?;
    host.set(
        "processAbort",
        Function::new(ctx.clone(), host_process_abort)?,
    )?;
    host.set(
        "processReadStdin",
        Function::new(ctx.clone(), host_process_read_stdin)?,
    )?;
    host.set(
        "processRegisterLifecycle",
        Function::new(ctx.clone(), host_process_register_lifecycle)?,
    )?;
    host.set(
        "processSignalSubscribe",
        Function::new(ctx.clone(), host_process_signal_subscribe)?,
    )?;
    host.set(
        "processSignalUnsubscribe",
        Function::new(ctx.clone(), host_process_signal_unsubscribe)?,
    )?;

    let exit_get_state = Rc::clone(&exit_state);
    host.set(
        "processGetExitCode",
        Function::new(ctx.clone(), move || -> Option<i32> {
            exit_get_state.borrow().exit_code
        })?,
    )?;

    let exit_set_state = Rc::clone(&exit_state);
    host.set(
        "processSetExitCode",
        Function::new(ctx.clone(), move |code: Opt<Option<i32>>| {
            exit_set_state.borrow_mut().exit_code = code.0.flatten();
        })?,
    )?;

    host.set(
        "processExit",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'_>, code: Opt<Option<i32>>| -> Result<()> {
                {
                    let mut guard = exit_state.borrow_mut();
                    guard.exited = true;
                    if let Some(c) = code.0.flatten() {
                        guard.exit_code = Some(c);
                    } else if guard.exit_code.is_none() {
                        guard.exit_code = Some(0);
                    }
                }
                Err(Exception::throw_internal(&ctx, "process exited"))
            },
        )?,
    )?;

    host.set(
        "bufferEncode",
        Function::new(ctx.clone(), host_buffer_encode)?,
    )?;
    host.set(
        "bufferEncodeUtf16",
        Function::new(ctx.clone(), host_buffer_encode_utf16)?,
    )?;
    host.set(
        "bufferCompare",
        Function::new(ctx.clone(), host_buffer_compare)?,
    )?;
    host.set(
        "bufferDecode",
        Function::new(ctx.clone(), host_buffer_decode)?,
    )?;
    host.set(
        "bufferDecodeBase64Bounded",
        Function::new(ctx.clone(), host_buffer_decode_base64_bounded)?,
    )?;
    host.set(
        "bufferByteLength",
        Function::new(ctx.clone(), host_buffer_byte_length)?,
    )?;
    host.set(
        "bufferIsUtf8",
        Function::new(ctx.clone(), host_buffer_is_utf8)?,
    )?;
    host.set(
        "bufferIsAscii",
        Function::new(ctx.clone(), host_buffer_is_ascii)?,
    )?;

    host.set(
        "urlFileToPath",
        Function::new(ctx.clone(), host_url_file_to_path)?,
    )?;
    host.set(
        "urlFileToPathBuffer",
        Function::new(ctx.clone(), host_url_file_to_path_buffer)?,
    )?;
    host.set(
        "urlPathToFile",
        Function::new(ctx.clone(), host_url_path_to_file)?,
    )?;
    host.set(
        "urlDomainToAscii",
        Function::new(ctx.clone(), host_url_domain_to_ascii)?,
    )?;
    host.set(
        "urlDomainToUnicode",
        Function::new(ctx.clone(), host_url_domain_to_unicode)?,
    )?;

    host.set(
        "fsPermissionGate",
        Function::new(ctx.clone(), host_fs_permission_gate)?,
    )?;
    host.set(
        "fsPermissionGateFd",
        Function::new(ctx.clone(), host_fs_permission_gate_fd)?,
    )?;

    #[cfg(feature = "npm")]
    {
        host.set(
            "fsIsNpmPath",
            Function::new(ctx.clone(), |path: String| {
                vaeljs_node_core::url::npm_fs_path(&path).is_some()
            })?,
        )?;
        host.set(
            "fsNpmRead",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, path: String| {
                let bytes = with_npm_fs_entry(&ctx, &path, |entry| {
                    entry.file()?.read(DEFAULT_MAX_FS_READ_BYTES as usize)
                })?;
                TypedArray::<u8>::new(ctx, bytes)
            })?,
        )?;
        host.set(
            "fsNpmStat",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, path: String| {
                let metadata = with_npm_fs_entry(&ctx, &path, |entry| Ok(entry.metadata()))?;
                npm_fs_json(&ctx, serde_json::to_string(&metadata))
            })?,
        )?;
        host.set(
            "fsNpmReaddir",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, path: String, recursive: bool| {
                    let entries =
                        with_npm_fs_entry(&ctx, &path, |entry| entry.read_dir(recursive))?;
                    npm_fs_json(&ctx, serde_json::to_string(&entries))
                },
            )?,
        )?;
    }

    host.set(
        "fsReadFileSync",
        Function::new(ctx.clone(), host_fs_read_file_sync)?,
    )?;
    host.set(
        "fsWriteFileSync",
        Function::new(ctx.clone(), host_fs_write_file_sync)?,
    )?;
    host.set(
        "fsExistsSync",
        Function::new(ctx.clone(), host_fs_exists_sync)?,
    )?;
    host.set("fsStatSync", Function::new(ctx.clone(), host_fs_stat_sync)?)?;
    host.set(
        "fsReaddirSync",
        Function::new(ctx.clone(), host_fs_readdir_sync)?,
    )?;
    host.set(
        "fsReaddirRecursiveSync",
        Function::new(ctx.clone(), host_fs_readdir_recursive_sync)?,
    )?;
    host.set(
        "fsUtimesSync",
        Function::new(ctx.clone(), host_fs_utimes_sync)?,
    )?;
    host.set(
        "fsMkdirSync",
        Function::new(ctx.clone(), host_fs_mkdir_sync)?,
    )?;
    host.set("fsRmSync", Function::new(ctx.clone(), host_fs_rm_sync)?)?;
    host.set(
        "fsUnlinkSync",
        Function::new(ctx.clone(), host_fs_unlink_sync)?,
    )?;
    host.set(
        "fsRenameSync",
        Function::new(ctx.clone(), host_fs_rename_sync)?,
    )?;
    host.set(
        "fsCopyFileSync",
        Function::new(ctx.clone(), host_fs_copy_file_sync)?,
    )?;
    host.set(
        "fsRealpathSync",
        Function::new(ctx.clone(), host_fs_realpath_sync)?,
    )?;
    host.set(
        "fsMkdtempSync",
        Function::new(ctx.clone(), host_fs_mkdtemp_sync)?,
    )?;
    host.set(
        "fsMkstempSync",
        Function::new(ctx.clone(), host_fs_mkstemp_sync)?,
    )?;
    host.set(
        "fsOpenConstants",
        Function::new(ctx.clone(), host_fs_open_constants)?,
    )?;
    host.set("fsOpenSync", Function::new(ctx.clone(), host_fs_open_sync)?)?;
    host.set("fsReadSync", Function::new(ctx.clone(), host_fs_read_sync)?)?;
    host.set(
        "fsWriteSync",
        Function::new(ctx.clone(), host_fs_write_sync)?,
    )?;
    host.set(
        "fsCloseSync",
        Function::new(ctx.clone(), host_fs_close_sync)?,
    )?;
    host.set(
        "fsFstatSync",
        Function::new(ctx.clone(), host_fs_fstat_sync)?,
    )?;
    host.set(
        "fsFsyncSync",
        Function::new(ctx.clone(), host_fs_fsync_sync)?,
    )?;
    host.set(
        "fsFtruncateSync",
        Function::new(ctx.clone(), host_fs_ftruncate_sync)?,
    )?;
    host.set(
        "fsTruncateSync",
        Function::new(ctx.clone(), host_fs_truncate_sync)?,
    )?;
    host.set(
        "fsAccessSync",
        Function::new(ctx.clone(), host_fs_access_sync)?,
    )?;
    host.set(
        "fsSymlinkSync",
        Function::new(ctx.clone(), host_fs_symlink_sync)?,
    )?;
    host.set(
        "fsReadlinkSync",
        Function::new(ctx.clone(), host_fs_readlink_sync)?,
    )?;
    host.set(
        "fsChmodSync",
        Function::new(ctx.clone(), host_fs_chmod_sync)?,
    )?;
    host.set("fsCpSync", Function::new(ctx.clone(), host_fs_cp_sync)?)?;
    host.set("fsLinkSync", Function::new(ctx.clone(), host_fs_link_sync)?)?;
    host.set(
        "fsChownSync",
        Function::new(ctx.clone(), host_fs_chown_sync)?,
    )?;
    host.set(
        "fsLchownSync",
        Function::new(ctx.clone(), host_fs_lchown_sync)?,
    )?;
    host.set(
        "fsLchmodSync",
        Function::new(ctx.clone(), host_fs_lchmod_sync)?,
    )?;
    host.set(
        "fsLutimesSync",
        Function::new(ctx.clone(), host_fs_lutimes_sync)?,
    )?;
    host.set(
        "fsStatfsSync",
        Function::new(ctx.clone(), host_fs_statfs_sync)?,
    )?;
    host.set(
        "fsFdatasyncSync",
        Function::new(ctx.clone(), host_fs_fdatasync_sync)?,
    )?;
    host.set(
        "fsFchmodSync",
        Function::new(ctx.clone(), host_fs_fchmod_sync)?,
    )?;
    host.set(
        "fsFchownSync",
        Function::new(ctx.clone(), host_fs_fchown_sync)?,
    )?;
    host.set(
        "fsFutimesSync",
        Function::new(ctx.clone(), host_fs_futimes_sync)?,
    )?;

    host.set(
        "childSpawnSync",
        Function::new(ctx.clone(), host_child_spawn_sync)?,
    )?;

    host.set(
        "cryptoRandomBytes",
        Function::new(ctx.clone(), host_crypto_random_bytes)?,
    )?;
    host.set(
        "cryptoAsymmetric",
        Function::new(ctx.clone(), host_crypto_asymmetric)?,
    )?;
    host.set(
        "cryptoRandomUUID",
        Function::new(ctx.clone(), host_crypto_random_uuid)?,
    )?;
    host.set(
        "cryptoRandomInt",
        Function::new(ctx.clone(), host_crypto_random_int)?,
    )?;
    host.set(
        "cryptoHashCreate",
        Function::new(ctx.clone(), host_crypto_hash_create)?,
    )?;
    host.set(
        "cryptoHmacCreate",
        Function::new(ctx.clone(), host_crypto_hmac_create)?,
    )?;
    host.set(
        "cryptoHashUpdate",
        Function::new(ctx.clone(), host_crypto_hash_update)?,
    )?;
    host.set(
        "cryptoHashDigest",
        Function::new(ctx.clone(), host_crypto_hash_digest)?,
    )?;
    host.set(
        "cryptoHashClose",
        Function::new(ctx.clone(), host_crypto_hash_close)?,
    )?;
    host.set(
        "cryptoHashClone",
        Function::new(ctx.clone(), host_crypto_hash_clone)?,
    )?;
    host.set(
        "cryptoPbkdf2Sync",
        Function::new(ctx.clone(), host_crypto_pbkdf2_sync)?,
    )?;
    host.set(
        "cryptoScryptSync",
        Function::new(ctx.clone(), host_crypto_scrypt_sync)?,
    )?;
    host.set(
        "cryptoHkdfSync",
        Function::new(ctx.clone(), host_crypto_hkdf_sync)?,
    )?;
    host.set(
        "cryptoTimingSafeEqual",
        Function::new(ctx.clone(), host_crypto_timing_safe_equal)?,
    )?;
    host.set(
        "cryptoCipherCreate",
        Function::new(ctx.clone(), host_crypto_cipher_create)?,
    )?;
    host.set(
        "cryptoCipherUpdate",
        Function::new(ctx.clone(), host_crypto_cipher_update)?,
    )?;
    host.set(
        "cryptoCipherFinal",
        Function::new(ctx.clone(), host_crypto_cipher_final)?,
    )?;
    host.set(
        "cryptoCipherSetPadding",
        Function::new(ctx.clone(), host_crypto_cipher_set_padding)?,
    )?;
    host.set(
        "cryptoCipherSetAad",
        Function::new(ctx.clone(), host_crypto_cipher_set_aad)?,
    )?;
    host.set(
        "cryptoCipherSetPlaintextLength",
        Function::new(ctx.clone(), host_crypto_cipher_set_plaintext_length)?,
    )?;
    host.set(
        "cryptoCipherSetTag",
        Function::new(ctx.clone(), host_crypto_cipher_set_tag)?,
    )?;
    host.set(
        "cryptoCipherAuthTag",
        Function::new(ctx.clone(), host_crypto_cipher_auth_tag)?,
    )?;
    host.set(
        "cryptoCipherClose",
        Function::new(ctx.clone(), host_crypto_cipher_close)?,
    )?;

    host.set(
        "zlibGzipSync",
        Function::new(ctx.clone(), host_zlib_gzip_sync)?,
    )?;
    host.set(
        "zlibGunzipSync",
        Function::new(ctx.clone(), host_zlib_gunzip_sync)?,
    )?;
    host.set(
        "zlibDeflateSync",
        Function::new(ctx.clone(), host_zlib_deflate_sync)?,
    )?;
    host.set(
        "zlibInflateSync",
        Function::new(ctx.clone(), host_zlib_inflate_sync)?,
    )?;
    host.set(
        "zlibDeflateRawSync",
        Function::new(ctx.clone(), host_zlib_deflate_raw_sync)?,
    )?;
    host.set(
        "zlibInflateRawSync",
        Function::new(ctx.clone(), host_zlib_inflate_raw_sync)?,
    )?;
    host.set(
        "zlibUnzipSync",
        Function::new(ctx.clone(), host_zlib_unzip_sync)?,
    )?;
    host.set("zlibCrc32", Function::new(ctx.clone(), host_zlib_crc32)?)?;
    host.set(
        "zlibBrotliCompressSync",
        Function::new(ctx.clone(), host_zlib_brotli_compress_sync)?,
    )?;
    host.set(
        "zlibBrotliDecompressSync",
        Function::new(ctx.clone(), host_zlib_brotli_decompress_sync)?,
    )?;
    host.set(
        "zlibZstdCompressSync",
        Function::new(ctx.clone(), host_zlib_zstd_compress_sync)?,
    )?;
    host.set(
        "zlibZstdDecompressSync",
        Function::new(ctx.clone(), host_zlib_zstd_decompress_sync)?,
    )?;

    host.set(
        "utilIsProxy",
        Function::new(ctx.clone(), host_util_is_proxy)?,
    )?;
    host.set(
        "utilProxyTarget",
        Function::new(ctx.clone(), host_util_proxy_target)?,
    )?;
    host.set(
        "utilProxyHandler",
        Function::new(ctx.clone(), host_util_proxy_handler)?,
    )?;
    host.set(
        "utilPromiseState",
        Function::new(ctx.clone(), host_util_promise_state)?,
    )?;
    host.set(
        "utilPromiseResult",
        Function::new(ctx.clone(), host_util_promise_result)?,
    )?;
    let trace_sigint_state = install_util_brand_checks(ctx, &host)?;
    let tty_stdout_custom = tty_stdout.is_some();
    let tty_stderr_custom = tty_stderr.is_some();
    host.set(
        "ttyIsatty",
        Function::new(ctx.clone(), move |fd| {
            host_tty_isatty(
                tty_stdout.as_ref(),
                tty_stderr.as_ref(),
                force_tty,
                info_stdin_terminal,
                fd,
            )
        })?,
    )?;
    host.set(
        "ttyWindowSize",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, fd: f64| {
            host_tty_window_size(ctx, fd, tty_stdout_custom, tty_stderr_custom)
        })?,
    )?;
    host.set(
        "ttySetRawMode",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, fd: f64, raw: bool| {
            host_tty_set_raw_mode(ctx, fd, raw, tty_stdout_custom, tty_stderr_custom)
        })?,
    )?;
    host.set(
        "ttyRestoreAllRawModes",
        Function::new(ctx.clone(), host_tty_restore_all_raw_modes)?,
    )?;
    host.set(
        "ttyRead",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, fd: f64, max_bytes: usize| {
                host_tty_read(ctx, fd, max_bytes, tty_stdout_custom, tty_stderr_custom)
            },
        )?,
    )?;
    host.set(
        "ttyWrite",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, fd: f64, data: Value<'js>| {
                host_tty_write(ctx, fd, data, tty_stdout_custom, tty_stderr_custom)
            },
        )?,
    )?;

    #[cfg(not(target_arch = "wasm32"))]
    {
        macro_rules! bind_reactor {
            ($name:expr, |$ctx:ident, $r:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
                let r_clone = Rc::clone(reactor);
                host.set(
                    $name,
                    Function::new(ctx.clone(), move |$ctx: Ctx<'js> $(, $arg: $ty)*| {
                        let $r = &r_clone;
                        $body
                    })?,
                )?;
            }};
        }

        bind_reactor!("fsReadFileAsync", |ctx, r, path: String| {
            host_fs_read_file_async(ctx, r, path)
        });
        #[cfg(feature = "npm")]
        bind_reactor!("fsNpmReadAsync", |ctx, r, path: String| {
            host_fs_npm_read_async(ctx, r, path)
        });
        bind_reactor!(
            "fsWriteFileAsync",
            |ctx,
             r,
             path: String,
             data: Value<'js>,
             append: bool,
             mode: u32,
             flags: Opt<Value<'js>>| {
                host_fs_write_file_async(ctx, r, path, data, append, mode, flags)
            }
        );
        bind_reactor!("fsStatAsync", |ctx, r, path: String, follow: bool| {
            host_fs_stat_async(ctx, r, path, follow)
        });
        bind_reactor!("fsReaddirAsync", |ctx, r, path: String| {
            host_fs_readdir_async(ctx, r, path)
        });
        bind_reactor!("fsReaddirRecursiveAsync", |ctx, r, path: String| {
            host_fs_readdir_recursive_async(ctx, r, path)
        });
        bind_reactor!(
            "fsUtimesAsync",
            |ctx, r, path: String, atime: f64, mtime: f64| {
                host_fs_utimes_async(ctx, r, path, atime, mtime)
            }
        );
        bind_reactor!(
            "fsMkdirAsync",
            |ctx, r, path: String, recursive: bool, mode: u32| {
                host_fs_mkdir_async(ctx, r, path, recursive, mode)
            }
        );
        bind_reactor!(
            "fsRmAsync",
            |ctx, r, path: String, recursive: bool, force: bool| {
                host_fs_rm_async(ctx, r, path, recursive, force)
            }
        );
        bind_reactor!("fsUnlinkAsync", |ctx, r, path: String| {
            host_fs_unlink_async(ctx, r, path)
        });
        bind_reactor!(
            "fsRenameAsync",
            |ctx, r, old_path: String, new_path: String| {
                host_fs_rename_async(ctx, r, old_path, new_path)
            }
        );
        bind_reactor!(
            "fsCopyFileAsync",
            |ctx, r, src: String, dest: String, overwrite: bool| {
                host_fs_copy_file_async(ctx, r, src, dest, overwrite)
            }
        );
        bind_reactor!("fsRealpathAsync", |ctx, r, path: String| {
            host_fs_realpath_async(ctx, r, path)
        });
        bind_reactor!("fsMkdtempAsync", |ctx, r, prefix: String| {
            host_fs_mkdtemp_async(ctx, r, prefix)
        });
        bind_reactor!("fsMkstempAsync", |ctx, r, prefix: String| {
            host_fs_mkstemp_async(ctx, r, prefix)
        });
        bind_reactor!(
            "fsOpenAsync",
            |ctx, r, path: String, flags: Value<'js>, mode: Opt<Value<'js>>| {
                host_fs_open_async(ctx, r, path, flags, mode)
            }
        );
        bind_reactor!(
            "fsReadAsync",
            |ctx,
             r,
             fd: f64,
             target: Value<'js>,
             pos: Opt<Value<'js>>,
             big_pos: Opt<Option<String>>| {
                host_fs_read_async(ctx, r, fd, target, pos, big_pos)
            }
        );
        bind_reactor!(
            "fsWriteAsync",
            |ctx,
             r,
             fd: f64,
             data: Value<'js>,
             pos: Opt<Value<'js>>,
             big_pos: Opt<Option<String>>| {
                host_fs_write_async(ctx, r, fd, data, pos, big_pos)
            }
        );
        bind_reactor!("fsCloseAsync", |ctx, r, fd: f64| {
            host_fs_close_async(ctx, r, fd)
        });
        bind_reactor!("fsFstatAsync", |ctx, r, fd: f64| {
            host_fs_fstat_async(ctx, r, fd)
        });
        bind_reactor!("fsFsyncAsync", |ctx, r, fd: f64| {
            host_fs_fsync_async(ctx, r, fd)
        });
        bind_reactor!("fsFdatasyncAsync", |ctx, r, fd: f64| {
            host_fs_fdatasync_async(ctx, r, fd)
        });
        bind_reactor!("fsFtruncateAsync", |ctx, r, fd: f64, len: f64| {
            host_fs_ftruncate_async(ctx, r, fd, len)
        });
        bind_reactor!("fsFchmodAsync", |ctx, r, fd: f64, mode: f64| {
            host_fs_fchmod_async(ctx, r, fd, mode)
        });
        bind_reactor!("fsTruncateAsync", |ctx, r, path: String, len: f64| {
            host_fs_truncate_async(ctx, r, path, len)
        });
        bind_reactor!("fsAccessAsync", |ctx, r, path: String, mode: f64| {
            host_fs_access_async(ctx, r, path, mode)
        });
        bind_reactor!(
            "fsSymlinkAsync",
            |ctx, r, target: String, path: String, kind: Opt<Option<String>>| {
                host_fs_symlink_async(ctx, r, target, path, kind)
            }
        );
        bind_reactor!("fsReadlinkAsync", |ctx, r, path: String| {
            host_fs_readlink_async(ctx, r, path)
        });
        bind_reactor!("fsChmodAsync", |ctx, r, path: String, mode: f64| {
            host_fs_chmod_async(ctx, r, path, mode)
        });
        bind_reactor!(
            "fsCpAsync",
            |ctx, r, src: String, dest: String, opts_obj: Object<'js>| {
                host_fs_cp_async(ctx, r, src, dest, opts_obj)
            }
        );
        bind_reactor!(
            "fsLinkAsync",
            |ctx, r, existing_path: String, new_path: String| {
                host_fs_link_async(ctx, r, existing_path, new_path)
            }
        );
        bind_reactor!(
            "fsChownAsync",
            |ctx, r, path: String, uid: Opt<Value<'js>>, gid: Opt<Value<'js>>| {
                host_fs_chown_async(ctx, r, path, uid, gid)
            }
        );
        bind_reactor!(
            "fsLchownAsync",
            |ctx, r, path: String, uid: Opt<Value<'js>>, gid: Opt<Value<'js>>| {
                host_fs_lchown_async(ctx, r, path, uid, gid)
            }
        );
        bind_reactor!("fsLchmodAsync", |ctx, r, path: String, mode: f64| {
            host_fs_lchmod_async(ctx, r, path, mode)
        });
        bind_reactor!(
            "fsLutimesAsync",
            |ctx, r, path: String, atime: f64, mtime: f64| {
                host_fs_lutimes_async(ctx, r, path, atime, mtime)
            }
        );
        bind_reactor!("fsStatfsAsync", |ctx, r, path: String| {
            host_fs_statfs_async(ctx, r, path)
        });
        bind_reactor!(
            "fsFchownAsync",
            |ctx, r, fd: f64, uid: Opt<Value<'js>>, gid: Opt<Value<'js>>| {
                host_fs_fchown_async(ctx, r, fd, uid, gid)
            }
        );
        bind_reactor!(
            "fsFutimesAsync",
            |ctx, r, fd: f64, atime: f64, mtime: f64| {
                host_fs_futimes_async(ctx, r, fd, atime, mtime)
            }
        );
        bind_reactor!(
            "fsWatch",
            |ctx, r, target_path: String, opts_obj: Object<'js>, on_event: Function<'js>| {
                host_fs_watch(ctx, r, target_path, opts_obj, on_event)
            }
        );
        {
            let r_close = Rc::clone(reactor);
            host.set(
                "fsWatchClose",
                Function::new(ctx.clone(), move |id: f64| {
                    host_fs_watch_close(&r_close, id)
                })?,
            )?;
            let r_ref = Rc::clone(reactor);
            host.set(
                "fsWatchRef",
                Function::new(ctx.clone(), move |id: f64| host_fs_watch_ref(&r_ref, id))?,
            )?;
            let r_unref = Rc::clone(reactor);
            host.set(
                "fsWatchUnref",
                Function::new(ctx.clone(), move |id: f64| {
                    host_fs_watch_unref(&r_unref, id)
                })?,
            )?;
        }

        {
            let table = Arc::clone(&child_table);
            let reactor_exec = Rc::clone(reactor);
            host.set(
                "childExecFileAsync",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>,
                          command: String,
                          args: Array<'js>,
                          opts_obj: Object<'js>| {
                        host_child_exec_file_async(
                            ctx,
                            &reactor_exec,
                            &table,
                            command,
                            args,
                            opts_obj,
                        )
                    },
                )?,
            )?;
        }
        {
            let table = Arc::clone(&child_table);
            host.set(
                "childSpawn",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>,
                          command: String,
                          args: Array<'js>,
                          opts_obj: Object<'js>| {
                        host_child_spawn(ctx, &table, command, args, opts_obj)
                    },
                )?,
            )?;
            let table = Arc::clone(&child_table);
            let reactor_read = Rc::clone(reactor);
            host.set(
                "childRead",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64, which: f64| {
                    host_child_read(ctx, &reactor_read, &table, id, which)
                })?,
            )?;
            let table = Arc::clone(&child_table);
            let reactor_write = Rc::clone(reactor);
            host.set(
                "childStdinWrite",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>, id: f64, data: Value<'js>| {
                        host_child_stdin_write(ctx, &reactor_write, &table, id, data)
                    },
                )?,
            )?;
            let table = Arc::clone(&child_table);
            host.set(
                "childStdinClose",
                Function::new(ctx.clone(), move |id: f64| {
                    host_child_stdin_close(&table, id)
                })?,
            )?;
            let table = Arc::clone(&child_table);
            let reactor_wait = Rc::clone(reactor);
            host.set(
                "childWait",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
                    host_child_wait(ctx, &reactor_wait, &table, id)
                })?,
            )?;
            let table = Arc::clone(&child_table);
            host.set(
                "childKill",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>, id: f64, signal: Option<Value<'js>>| {
                        host_child_kill(&ctx, &table, id, signal)
                    },
                )?,
            )?;
            let table = Arc::clone(&child_table);
            host.set(
                "childRelease",
                Function::new(ctx.clone(), move |id: f64| host_child_release(&table, id))?,
            )?;
            let table = Arc::clone(&child_table);
            let reactor_ref = Rc::clone(reactor);
            host.set(
                "childRef",
                Function::new(ctx.clone(), move |id: f64| {
                    host_child_set_ref(&reactor_ref, &table, id, false)
                })?,
            )?;
            let table = Arc::clone(&child_table);
            let reactor_unref = Rc::clone(reactor);
            host.set(
                "childUnref",
                Function::new(ctx.clone(), move |id: f64| {
                    host_child_set_ref(&reactor_unref, &table, id, true)
                })?,
            )?;
        }

        bind_reactor!(
            "cryptoAsymmetricAsync",
            |ctx,
             r,
             op: String,
             opts: String,
             key: Value<'js>,
             data: Value<'js>,
             extra: Value<'js>| {
                host_crypto_asymmetric_async(ctx, r, op, opts, key, data, extra)
            }
        );
        bind_reactor!(
            "cryptoPbkdf2Async",
            |ctx,
             r,
             pw: Value<'js>,
             salt: Value<'js>,
             iterations: u32,
             keylen: usize,
             digest: String| {
                host_crypto_pbkdf2_async(ctx, r, pw, salt, iterations, keylen, digest)
            }
        );
        bind_reactor!("cryptoScryptAsync", |ctx, r, args: Rest<Value<'js>>| {
            host_crypto_scrypt_async(ctx, r, args)
        });
        bind_reactor!(
            "cryptoHkdfAsync",
            |ctx,
             r,
             digest: String,
             ikm: Value<'js>,
             salt: Value<'js>,
             info: Value<'js>,
             keylen: f64| {
                host_crypto_hkdf_async(ctx, r, digest, ikm, salt, info, keylen)
            }
        );
        bind_reactor!("cryptoRandomBytesAsync", |ctx, r, size: usize| {
            host_crypto_random_bytes_async(ctx, r, size)
        });

        bind_reactor!(
            "zlibGzipAsync",
            |ctx,
             r,
             data: Value<'js>,
             level: Opt<Value<'js>>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>| {
                zlib_compress_async(
                    ctx,
                    r,
                    data,
                    level,
                    max_output,
                    window_bits,
                    Opt(None),
                    zlib_gzip_with,
                )
            }
        );
        bind_reactor!(
            "zlibGunzipAsync",
            |ctx, r, data: Value<'js>, arg: Opt<Value<'js>>| {
                catch_to_rejected_promise(&ctx, |ctx| {
                    let max_output = parse_zlib_max_output(ctx, arg)?;
                    let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
                    spawn_node_async(
                        ctx,
                        r,
                        move || zlib_gunzip_with_consumed(&bytes, max_output),
                        |ctx, res| match res {
                            Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                                zlib_decompress_envelope(ctx, out)?.into_value(),
                            )),
                            Err(err) => core_error_outcome(ctx, err),
                        },
                    )
                })
            }
        );
        bind_reactor!(
            "zlibDeflateAsync",
            |ctx,
             r,
             data: Value<'js>,
             level: Opt<Value<'js>>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>,
             dictionary: Opt<Value<'js>>| {
                zlib_compress_async(
                    ctx,
                    r,
                    data,
                    level,
                    max_output,
                    window_bits,
                    dictionary,
                    zlib_deflate_with,
                )
            }
        );
        bind_reactor!(
            "zlibInflateAsync",
            |ctx,
             r,
             data: Value<'js>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>,
             dictionary: Opt<Value<'js>>| {
                zlib_decompress_async(
                    ctx,
                    r,
                    data,
                    max_output,
                    window_bits,
                    dictionary,
                    zlib_inflate_with_consumed,
                )
            }
        );
        bind_reactor!(
            "zlibDeflateRawAsync",
            |ctx,
             r,
             data: Value<'js>,
             level: Opt<Value<'js>>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>,
             dictionary: Opt<Value<'js>>| {
                zlib_compress_async(
                    ctx,
                    r,
                    data,
                    level,
                    max_output,
                    window_bits,
                    dictionary,
                    zlib_deflate_raw_with,
                )
            }
        );
        bind_reactor!(
            "zlibInflateRawAsync",
            |ctx,
             r,
             data: Value<'js>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>,
             dictionary: Opt<Value<'js>>| {
                zlib_decompress_async(
                    ctx,
                    r,
                    data,
                    max_output,
                    window_bits,
                    dictionary,
                    zlib_inflate_raw_with_consumed,
                )
            }
        );
        bind_reactor!(
            "zlibUnzipAsync",
            |ctx,
             r,
             data: Value<'js>,
             max_output: Opt<Value<'js>>,
             window_bits: Opt<Value<'js>>,
             dictionary: Opt<Value<'js>>| {
                zlib_decompress_async(
                    ctx,
                    r,
                    data,
                    max_output,
                    window_bits,
                    dictionary,
                    zlib_unzip_with_consumed,
                )
            }
        );
        bind_reactor!(
            "zlibBrotliCompressAsync",
            |ctx,
             r,
             data: Value<'js>,
             quality: Opt<Value<'js>>,
             lgwin: Opt<Value<'js>>,
             max_output: Opt<Value<'js>>| {
                catch_to_rejected_promise(&ctx, |ctx| {
                    let quality = parse_zlib_opt_u32(ctx, quality, "quality")?;
                    let lgwin = parse_zlib_opt_u32(ctx, lgwin, "lgwin")?;
                    let max_output = parse_zlib_max_output(ctx, max_output)?;
                    let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
                    spawn_node_async(
                        ctx,
                        r,
                        move || zlib_brotli_compress_with(&bytes, quality, lgwin, max_output),
                        |ctx, res| match res {
                            Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                                TypedArray::<u8>::new(ctx.clone(), out)?.into_value(),
                            )),
                            Err(err) => core_error_outcome(ctx, err),
                        },
                    )
                })
            }
        );
        bind_reactor!(
            "zlibBrotliDecompressAsync",
            |ctx, r, data: Value<'js>, arg: Opt<Value<'js>>| {
                catch_to_rejected_promise(&ctx, |ctx| {
                    let max_output = parse_zlib_max_output(ctx, arg)?;
                    let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
                    spawn_node_async(
                        ctx,
                        r,
                        move || zlib_brotli_decompress_with_consumed(&bytes, max_output),
                        |ctx, res| match res {
                            Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                                zlib_decompress_envelope(ctx, out)?.into_value(),
                            )),
                            Err(err) => core_error_outcome(ctx, err),
                        },
                    )
                })
            }
        );
        bind_reactor!(
            "zlibZstdCompressAsync",
            |ctx, r, data: Value<'js>, level: Opt<Value<'js>>, max_output: Opt<Value<'js>>| {
                catch_to_rejected_promise(&ctx, |ctx| {
                    let level = parse_zlib_level_signed(ctx, level)?;
                    let max_output = parse_zlib_max_output(ctx, max_output)?;
                    let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
                    spawn_node_async(
                        ctx,
                        r,
                        move || zlib_zstd_compress_with(&bytes, level, max_output),
                        |ctx, res| match res {
                            Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                                TypedArray::<u8>::new(ctx.clone(), out)?.into_value(),
                            )),
                            Err(err) => core_error_outcome(ctx, err),
                        },
                    )
                })
            }
        );
        bind_reactor!("zlibZstdDecompressAsync", |ctx,
                                                  r,
                                                  data: Value<'js>,
                                                  max_output: Opt<Value<'js>>,
                                                  window_log_max: Opt<
            Value<'js>,
        >| {
            catch_to_rejected_promise(&ctx, |ctx| {
                let max_output = parse_zlib_max_output(ctx, max_output)?;
                let window_log_max = parse_zlib_opt_u32(ctx, window_log_max, "windowLogMax")?;
                let bytes = read_bytes(ctx, &data, "expected Uint8Array")?;
                spawn_node_async(
                    ctx,
                    r,
                    move || zlib_zstd_decompress_with_consumed(&bytes, max_output, window_log_max),
                    |ctx, res| match res {
                        Ok(out) => Ok(crate::reactor::JsOutcome::Resolve(
                            zlib_decompress_envelope(ctx, out)?.into_value(),
                        )),
                        Err(err) => core_error_outcome(ctx, err),
                    },
                )
            })
        });
        host.set(
            "zlibStreamCreate",
            Function::new(ctx.clone(), host_zlib_stream_create)?,
        )?;
        host.set(
            "zlibStreamWrite",
            Function::new(ctx.clone(), host_zlib_stream_write)?,
        )?;
        host.set(
            "zlibStreamFinish",
            Function::new(ctx.clone(), host_zlib_stream_finish)?,
        )?;
        host.set(
            "zlibStreamFlush",
            Function::new(ctx.clone(), host_zlib_stream_flush)?,
        )?;
        host.set(
            "zlibStreamDestroy",
            Function::new(ctx.clone(), host_zlib_stream_destroy)?,
        )?;

        #[cfg(feature = "timers")]
        {
            bind_reactor!(
                "timerSchedule",
                |ctx, r, delay_ms: f64, is_repeat: bool, cb: Function<'js>| {
                    host_timer_schedule(ctx, r, delay_ms, is_repeat, cb)
                }
            );
            bind_reactor!("timerImmediate", |ctx, r, cb: Function<'js>| {
                host_timer_immediate(ctx, r, cb)
            });
            let r_cancel = Rc::clone(reactor);
            host.set(
                "timerCancel",
                Function::new(ctx.clone(), move |id: Value<'_>| {
                    host_timer_cancel(&r_cancel, id);
                })?,
            )?;
            let r_ref = Rc::clone(reactor);
            host.set(
                "timerRef",
                Function::new(ctx.clone(), move |id: f64| {
                    host_timer_ref(&r_ref, id);
                })?,
            )?;
            let r_unref = Rc::clone(reactor);
            host.set(
                "timerUnref",
                Function::new(ctx.clone(), move |id: f64| {
                    host_timer_unref(&r_unref, id);
                })?,
            )?;
        }
    }

    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    {
        let web_fetch = WebFetchLiteState::new(memory_limit);
        let _ = ctx.store_userdata(LiteWebFetchTracker {
            state: Arc::clone(&web_fetch),
        });
        let wf_start = Arc::clone(&web_fetch);
        let wf_reactor_start = Rc::clone(reactor);
        host.set(
            "webFetchStart",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      url: Value<'js>,
                      method: Value<'js>,
                      headers: Array<'js>,
                      body: Value<'js>,
                      redirect: Value<'js>,
                      request_id: u32| {
                    host_web_fetch_start(
                        ctx,
                        &wf_reactor_start,
                        &wf_start,
                        url,
                        method,
                        headers,
                        body,
                        redirect,
                        request_id,
                    )
                },
            )?,
        )?;
        let wf_read = Arc::clone(&web_fetch);
        let wf_reactor_read = Rc::clone(reactor);
        host.set(
            "webFetchRead",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, body_id: u32| {
                host_web_fetch_read(ctx, &wf_reactor_read, &wf_read, body_id)
            })?,
        )?;
        let wf_cancel = Arc::clone(&web_fetch);
        let wf_reactor_cancel = Rc::clone(reactor);
        host.set(
            "webFetchCancel",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, request_id: u32| {
                host_web_fetch_cancel(&ctx, &wf_reactor_cancel, &wf_cancel, request_id)
            })?,
        )?;
    }

    #[cfg(not(all(feature = "vael-fetch", not(target_arch = "wasm32"))))]
    {
        let _ = memory_limit;
        host.set(
            "webFetchStart",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, _args: Rest<Value<'js>>| {
                let _ = Exception::throw_type(&ctx, "fetch is not available in this build");
                let exc = ctx.catch();
                rejected_promise(&ctx, exc)
            })?,
        )?;
        host.set(
            "webFetchRead",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, _args: Rest<Value<'js>>| {
                let _ = Exception::throw_type(&ctx, "fetch is not available in this build");
                let exc = ctx.catch();
                rejected_promise(&ctx, exc)
            })?,
        )?;
        host.set(
            "webFetchCancel",
            Function::new(ctx.clone(), |_request_id: u32| {})?,
        )?;
    }

    #[cfg(not(target_arch = "wasm32"))]
    if enable_cjs {
        host.set(
            "createRequire",
            Function::new(ctx.clone(), cjs_create_require)?,
        )?;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = enable_cjs;

    #[cfg(not(target_arch = "wasm32"))]
    if let Some(install) = worker_install {
        crate::worker_threads::install_host(ctx, &host, install, reactor)?;
    }

    // Snapshot the installed console before user code can replace it. The
    // core factory reads this own property and must not touch the global.
    let bootstrap_console = ctx.globals().get::<_, Value>("console")?;
    host.set("bootstrapConsole", bootstrap_console)?;
    freeze_native(ctx, &host)?;
    let load_group = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, group: String| -> Result<Value<'js>> {
            let Some(src) = vaeljs_node_core::lazy_node_group_source(&group, false) else {
                return Err(Exception::throw_type(
                    &ctx,
                    &format!("unknown or unsupported node module group: {group}"),
                ));
            };
            ctx.eval(src)
        },
    )?;
    let root: Object<'js> = {
        let factory: Function<'js> = ctx.eval(vaeljs_node_core::NODE_COMPAT_CORE_FACTORY_SOURCE)?;
        let web = crate::web_platform::install(ctx, allow_web_crypto)?;
        factory.call((host, load_group, web))?
    };
    if !blocked_builtins.is_empty() {
        let setter: Function<'js> = root.get("__vaelSetBlockedBuiltins")?;
        let list = rquickjs::Array::new(ctx.clone())?;
        for (index, specifier) in blocked_builtins.iter().enumerate() {
            list.set(index, rquickjs::String::from_str(ctx.clone(), specifier)?)?;
        }
        setter.call::<_, ()>((list,))?;
    }

    let get_mod = |key: &str| -> Result<Persistent<Object<'static>>> {
        let obj: Object<'js> = root.get(key)?;
        Ok(Persistent::save(ctx, obj))
    };
    let get_builtin_fn: Function<'js> = root.get("__vaelGetBuiltin")?;
    let get_builtin = Persistent::save(ctx, get_builtin_fn);

    let cipher_budget = Arc::new(CipherBudget::with_limits(
        MAX_OPEN_LITE_CIPHERS,
        MAX_OPEN_CIPHER_BYTES,
    ));

    #[cfg(not(target_arch = "wasm32"))]
    let is_worker = matches!(
        worker_install,
        Some(crate::worker_threads::WorkerInstall::Worker(_))
    );
    #[cfg(target_arch = "wasm32")]
    let is_worker = false;

    let (
        pending_lifecycle_uncaught,
        pending_lifecycle_unhandled,
        pending_lifecycle_finish,
        pending_lifecycle_finish_fatal,
        pending_lifecycle_signal,
    ) = match ctx.userdata::<PendingProcessLifecycle>() {
        Some(pending) => (
            pending.uncaught.take(),
            pending.unhandled.take(),
            pending.finish.take(),
            pending.finish_fatal.take(),
            pending.signal.take(),
        ),
        None => (None, None, None, None, None),
    };

    let state = NodeCompatState {
        path: get_mod("node:path")?,
        path_posix: get_mod("node:path/posix")?,
        path_win32: get_mod("node:path/win32")?,
        os: get_mod("node:os")?,
        process: get_mod("node:process")?,
        fs: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        fs_promises: RefCell::new(None),
        child_process: RefCell::new(None),
        buffer: get_mod("node:buffer")?,
        url: get_mod("node:url")?,
        crypto: get_mod("node:crypto")?,
        events: get_mod("node:events")?,
        util: get_mod("node:util")?,
        util_types: get_mod("node:util/types")?,
        assert: RefCell::new(None),
        assert_strict: RefCell::new(None),
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        timers: get_mod("node:timers")?,
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        timers_promises: get_mod("node:timers/promises")?,
        stream: RefCell::new(None),
        stream_promises: RefCell::new(None),
        stream_web: get_mod("node:stream/web")?,
        stream_consumers: RefCell::new(None),
        string_decoder: RefCell::new(None),
        querystring: RefCell::new(None),
        zlib: RefCell::new(None),
        diagnostics_channel: RefCell::new(None),
        perf_hooks: get_mod("node:perf_hooks")?,
        #[cfg(not(target_arch = "wasm32"))]
        net: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        tls: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        dns: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        dns_promises: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        http: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        https: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        http2: RefCell::new(None),
        tty: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        dgram: RefCell::new(None),
        module: RefCell::new(None),
        console: RefCell::new(None),
        readline: RefCell::new(None),
        readline_promises: RefCell::new(None),
        sea: RefCell::new(None),
        #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
        quic: RefCell::new(None),
        #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
        ffi: RefCell::new(None),
        #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
        ffi_runtime: Some(ffi_runtime),
        #[cfg(not(target_arch = "wasm32"))]
        repl: RefCell::new(None),
        async_hooks: get_mod("node:async_hooks")?,
        constants: RefCell::new(None),
        v8: RefCell::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        vm: RefCell::new(None),
        punycode: RefCell::new(None),
        node_test: RefCell::new(None),
        test_reporters: RefCell::new(None),
        worker_threads: RefCell::new(None),
        #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
        sqlite: RefCell::new(None),
        web_globals: Persistent::save(ctx, root.get::<_, Value<'js>>("__vaelWebGlobals")?),
        get_builtin,
        worker_env: if is_worker {
            ctx.userdata::<crate::vael::VaelState>()
                .map(|s| Rc::clone(&s.env_store))
        } else {
            None
        },
        process_env: RefCell::new(None),
        permissions: ctx
            .userdata::<crate::vael::VaelState>()
            .map(|s| std::sync::Arc::clone(&s.permissions))
            .unwrap_or_else(|| {
                std::sync::Arc::new(vaeljs_module_policy::permissions::PermissionEngine::deny_all())
            }),
        permission_cwd: ctx
            .userdata::<crate::vael::VaelState>()
            .map(|s| s.permission_cwd.clone())
            .unwrap_or_else(crate::perm_state::startup_cwd_canonical),
        permission_fast_path: ctx
            .userdata::<crate::vael::VaelState>()
            .map(|s| s.permission_fast_path)
            .unwrap_or(false),
        is_worker,
        trace_sigint: Some(trace_sigint_state),
        lifecycle_uncaught: RefCell::new(pending_lifecycle_uncaught),
        lifecycle_unhandled: RefCell::new(pending_lifecycle_unhandled),
        lifecycle_finish: RefCell::new(pending_lifecycle_finish),
        lifecycle_finish_fatal: RefCell::new(pending_lifecycle_finish_fatal),
        lifecycle_signal: RefCell::new(pending_lifecycle_signal),
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
        custom_stdin: stdin_sink.clone(),
        signal_pending: std::sync::Arc::new(std::sync::Mutex::new(
            std::collections::VecDeque::new(),
        )),
        raw_mode_fds: RefCell::new(std::collections::HashMap::new()),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        signal_subscriptions: RefCell::new(std::collections::HashMap::new()),
        fd_table: Arc::new(FdTable::new()),
        digest_table: RefCell::new(DigestTable::default()),
        cipher_table: RefCell::new(CipherTable::new(CipherLimits::default(), cipher_budget)),
        zlib_streams: RefCell::new(ZlibStreamTable::default()),
        #[cfg(not(target_arch = "wasm32"))]
        pending_read_targets: RefCell::new(HashMap::new()),
        #[cfg(not(target_arch = "wasm32"))]
        crypto_async_budget: Arc::new(NodeCryptoAsyncBudget::default()),
        #[cfg(not(target_arch = "wasm32"))]
        open_watchers: Arc::new(AtomicUsize::new(0)),
        #[cfg(not(target_arch = "wasm32"))]
        child_table: Arc::clone(&child_table),
        builtin_syncers: RefCell::new(Vec::new()),
    };
    let _ = ctx.store_userdata(state);
    if is_worker {
        // Install the snapshot captured by the parent before the worker started.
        #[cfg(not(target_arch = "wasm32"))]
        let env = match worker_install {
            Some(crate::worker_threads::WorkerInstall::Worker(role)) => role.process_env.clone(),
            _ => HashMap::new(),
        };
        #[cfg(target_arch = "wasm32")]
        let env = HashMap::new();
        install_process_env(ctx, env)?;
    }
    Ok(())
}

/// Replaces this context's owned `process.env` snapshot.
///
/// The worker bridge calls this with `options.env` from
/// `new Worker(..., { env })` so the worker observes its own copy instead of
/// the shared process environment. Must run after [`install`] stored
/// [`NodeCompatState`] and before user code executes. Writes through
/// `process.env` in either thread do not cross.
pub(super) fn install_process_env<'js>(
    ctx: &Ctx<'js>,
    entries: HashMap<String, String>,
) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let has_shared_worker_env = state.worker_env.is_some();
    if let Some(worker_env) = state.worker_env.as_ref() {
        let store = crate::vael::SharedEnvStore::from_snapshot(&entries).map_err(|error| {
            throw_with_code(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                &error.to_string(),
            )
        })?;
        *worker_env.borrow_mut() = store;
    }
    if !has_shared_worker_env {
        *state.process_env.borrow_mut() = Some(entries);
    }
    Ok(())
}

/// Installs default Web / WinterCG globals from the module objects stored by [`install`].
///
/// Always runs during `node-compat` setup on both native and `wasm32` (including
/// `node:worker_threads` workers). Does not install Node-specific globals
/// (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`).
pub(super) fn install_web_globals<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let root = Object::new(ctx.clone())?;
    root.set("__vaelWebGlobals", state.web_globals.clone().restore(ctx)?)?;
    #[cfg(any(
        feature = "vael-fs",
        feature = "virtual-fs",
        feature = "node-compat",
        feature = "vael-fetch"
    ))]
    {
        // The sealed signalState brand hook is stored on VaelState
        // whenever `node-compat` is enabled — INDEPENDENT of
        // `vael-fs`/`virtual-fs` — so Lite platform bindings (e.g.
        // FreeBSD rc verbs) can brand-check AbortSignals without
        // reading any mutable global. Existing bindAbort seam gives
        // the adapter intrinsic slot access without duck typing,
        // public getters, or AbortSignal source duplication.
        let bridge: Function = ctx.eval(
            r#"(bag => {
            const apply = Reflect.apply, create = Object.create;
            const hooks = create(null), wrapped = create(null);
            for (const key of Object.keys(bag)) wrapped[key] = bag[key];
            const bind = bag.bindAbort;
            wrapped.bindAbort = (Signal, Controller, add, remove) => {
                const noop = () => {};
                const abortedGet = Signal ? Object.getOwnPropertyDescriptor(Signal.prototype, "aborted")?.get : undefined;
                const reasonGet = Signal ? Object.getOwnPropertyDescriptor(Signal.prototype, "reason")?.get : undefined;
                hooks.signalBrand = value => {
                    const valid = add(value, noop);
                    if (valid) remove(value, noop);
                    return valid;
                };
                hooks.signalSubscribe = (value, callback) => {
                    add(value, callback);
                    let active = true;
                    return () => { if (active) { active = false; remove(value, callback); } };
                };
                // Pristine state probe (bootstrap-captured prototype
                // getters): shadowed `signal.aborted`/`signal.reason`
                // must never alter cancellation decisions made
                // through this hook (mirrors `fs_hooks.js`).
                hooks.signalState = value => {
                    if (!abortedGet || !hooks.signalBrand(value)) return null;
                    try {
                        return {
                            aborted: apply(abortedGet, value, []),
                            reason: reasonGet ? apply(reasonGet, value, []) : undefined,
                        };
                    } catch { return null; }
                };
                return apply(bind, undefined, [Signal, Controller, add, remove]);
            };
            return { wrapped, hooks };
        })"#,
        )?;
        let pair: Object = bridge.call((state.web_globals.clone().restore(ctx)?,))?;
        root.set("__vaelWebGlobals", pair.get::<_, Object>("wrapped")?)?;
        let hooks: Object = pair.get("hooks")?;
        let fs_state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        *fs_state.fs_signal_hooks.borrow_mut() = Some(Persistent::save(ctx, hooks));
    }
    root.set("node:buffer", state.buffer.clone().restore(ctx)?)?;
    root.set("node:url", state.url.clone().restore(ctx)?)?;
    // Blocklist-aware builtin lookup so the web-globals installer can gate
    // the `performance` surface on `node:perf_hooks` not being blocked
    // (NPERF-02).
    root.set("__vaelGetBuiltin", state.get_builtin.clone().restore(ctx)?)?;
    root.set("node:perf_hooks", state.perf_hooks.clone().restore(ctx)?)?;
    root.set("node:stream/web", state.stream_web.clone().restore(ctx)?)?;
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    root.set("node:timers", state.timers.clone().restore(ctx)?)?;
    static WEB_GLOBALS_SCRIPT: OnceLock<&'static str> = OnceLock::new();
    let factory_src = WEB_GLOBALS_SCRIPT.get_or_init(|| {
        Box::leak(format!("({})", vaeljs_node_core::WEB_GLOBALS_INSTALL_SOURCE).into_boxed_str())
    });
    let factory: Function = ctx.eval(*factory_src)?;
    let _: Value = factory.call((root,))?;
    Ok(())
}

/// Installs opt-in Node.js globals from the module objects stored by [`install`].
///
/// The module map is passed as an argument and is not published on `globalThis`.
/// The installer source is a named function declaration invoked as
/// `({factory})(root)`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn install_globals<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let root = Object::new(ctx.clone())?;
    root.set("node:process", state.process.clone().restore(ctx)?)?;
    root.set("node:buffer", state.buffer.clone().restore(ctx)?)?;
    // NTIM-01: blocklist-aware lookup so the node-globals installer can
    // drop `setImmediate`/`clearImmediate` when `node:timers` is blocked.
    root.set("__vaelGetBuiltin", state.get_builtin.clone().restore(ctx)?)?;
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    root.set("node:timers", state.timers.clone().restore(ctx)?)?;
    static NODE_GLOBALS_SCRIPT: OnceLock<&'static str> = OnceLock::new();
    let factory_src = NODE_GLOBALS_SCRIPT.get_or_init(|| {
        Box::leak(format!("({})", vaeljs_node_core::NODE_GLOBALS_INSTALL_SOURCE).into_boxed_str())
    });
    let factory: Function = ctx.eval(*factory_src)?;
    let _: Value = factory.call((root,))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn cjs_create_require<'js>(ctx: Ctx<'js>, filename: Value<'js>) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<crate::npm_cjs::NpmCjsRuntime>()
        .ok_or(rquickjs::Error::Unknown)?;
    let runtime = state.object.clone().restore(&ctx)?;
    let func: Function = runtime.get("createRequireForParent")?;
    func.call((filename,))
}

/// Returns the boot-captured `process.getBuiltinModule` function after [`install`].
pub(super) fn process_get_builtin<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.get_builtin.clone().restore(ctx)
}

fn resolve_module<'js>(
    ctx: &Ctx<'js>,
    canonical: &str,
    select: impl Fn(&NodeCompatState) -> &Persistent<Object<'static>>,
) -> Result<Object<'js>> {
    let _ = canonical;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    select(&state).clone().restore(ctx)
}

fn resolve_lazy_module<'js>(
    ctx: &Ctx<'js>,
    canonical: &str,
    select: impl Fn(&NodeCompatState) -> &RefCell<Option<Persistent<Object<'static>>>>,
) -> Result<Object<'js>> {
    let get_builtin = {
        let state = ctx
            .userdata::<NodeCompatState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(cached) = select(&state).borrow().as_ref() {
            return cached.clone().restore(ctx);
        }
        state.get_builtin.clone().restore(ctx)?
    };
    let obj: Object<'js> = get_builtin.call((canonical,))?;
    let state = ctx
        .userdata::<NodeCompatState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut slot = select(&state).borrow_mut();
    if let Some(cached) = slot.as_ref() {
        return cached.clone().restore(ctx);
    }
    *slot = Some(Persistent::save(ctx, obj.clone()));
    Ok(obj)
}

/// Sets one declared export on a raw `JSModuleDef` (H3).
///
/// `JS_SetModuleExport` takes ownership of the value reference it is
/// handed (and frees it on failure), so a `JS_DupValue` copy is passed
/// and the caller's `Value` drop balances its own reference.
fn set_module_export<'js>(
    ctx: &Ctx<'js>,
    def: std::ptr::NonNull<qjs::JSModuleDef>,
    name: &str,
    value: Value<'js>,
) -> Result<()> {
    let c_name = std::ffi::CString::new(name).map_err(|_| rquickjs::Error::InvalidExport)?;
    let raw_ctx = ctx.as_raw().as_ptr();
    // SAFETY: `def` is a context-owned module def retained at evaluate
    // time; `value` belongs to this context. The dup balances the
    // ownership `JS_SetModuleExport` consumes.
    let dup = unsafe { qjs::JS_DupValue(raw_ctx, value.as_raw()) };
    // SAFETY: see above.
    let res = unsafe { qjs::JS_SetModuleExport(raw_ctx, def.as_ptr(), c_name.as_ptr(), dup) };
    if res < 0 {
        return Err(rquickjs::Error::InvalidExport);
    }
    Ok(())
}

/// Re-sets every retained builtin module's named exports from its
/// module object (NMOD-05), through the retained raw `JSModuleDef`
/// (H3: no wrapper-type reinterpretation or layout assumption).
fn run_builtin_sync<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let Some(state) = ctx.userdata::<NodeCompatState>() else {
        return Ok(());
    };
    let entries: Vec<(usize, Vec<String>, Persistent<Object<'static>>)> = state
        .builtin_syncers
        .borrow()
        .iter()
        .map(|entry| (entry.def, entry.names.clone(), entry.obj.clone()))
        .collect();
    for (def_addr, names, obj_persistent) in &entries {
        let Some(def) = std::ptr::NonNull::new(*def_addr as *mut qjs::JSModuleDef) else {
            continue;
        };
        let obj = obj_persistent.clone().restore(ctx)?;
        let own_names: std::collections::HashSet<String> = obj
            .own_keys::<String>(rquickjs::Filter::new().string())
            .filter_map(|key| key.ok())
            .collect();
        for name in names {
            // C4 bypass (R3): never sync `node:module`'s `_cache` into
            // the ESM binding. The named binding stays permanently
            // bound to the inert object set at export time; only the
            // guarded `Module._cache` getter may expose the trusted
            // local cache view, and only to trusted local callers.
            if name.as_str() == "_cache" {
                continue;
            }
            let value: Value<'_> = if own_names.contains(name.as_str()) {
                obj.get(name.as_str())?
            } else {
                Value::new_undefined(ctx.clone())
            };
            set_module_export(ctx, def, name.as_str(), value)?;
        }
    }
    Ok(())
}

fn export_module_obj<'js>(
    ctx: &Ctx<'js>,
    def: std::ptr::NonNull<qjs::JSModuleDef>,
    names: &[&str],
    obj: Object<'js>,
) -> Result<()> {
    // NCONST-01: capture named exports through an own-property gate like
    // the V8 facade (`__vael_get_own`). A plain `obj.get` walks the
    // prototype chain and would serve a polluted `Object.prototype`
    // value for a name the module object does not actually own.
    let own_names: std::collections::HashSet<String> = obj
        .own_keys::<String>(rquickjs::Filter::new().string())
        .filter_map(|key| key.ok())
        .collect();
    for name in names {
        // C4 bypass (R3): `node:module`'s ESM `_cache` binding is
        // permanently bound to an inert null-prototype object, never
        // snapshotted from `Module._cache`. The guarded
        // `Module._cache` getter alone exposes the trusted local
        // cache view (to trusted local callers only); `run_builtin_sync`
        // likewise skips `_cache`, so `syncBuiltinESMExports()` can
        // never leak it into this binding for untrusted importers.
        let value: Value<'js> = if *name == "_cache" {
            let inert = Object::new(obj.ctx().clone())?;
            set_null_proto(obj.ctx(), &inert)?;
            inert.into_value()
        } else if own_names.contains(*name) {
            obj.get(*name)?
        } else {
            Value::new_undefined(obj.ctx().clone())
        };
        set_module_export(ctx, def, name, value)?;
    }
    set_module_export(ctx, def, "default", obj.clone().into_value())?;
    // Retain the raw def for `syncBuiltinESMExports` (NMOD-05, H3): a
    // later sync re-sets each named export from the (possibly
    // CJS-patched) module object via `JS_SetModuleExport` (see
    // `run_builtin_sync`), with no `Module`/`Exports` layout assumed.
    let persistent = Persistent::save(obj.ctx(), obj.clone());
    if let Some(state) = obj.ctx().userdata::<NodeCompatState>() {
        state.builtin_syncers.borrow_mut().push(BuiltinSyncEntry {
            def: def.as_ptr() as usize,
            names: names.iter().map(|name| (*name).to_owned()).collect(),
            obj: persistent,
        });
    }
    Ok(())
}

/// A builtin module registered directly on a raw `JSModuleDef` (H3).
///
/// Registration goes through `JS_NewCModule` with our own eval
/// callback, so the def pointer is captured cleanly at evaluate time
/// instead of being recovered from a wrapper type.
pub(super) trait RawNodeModule {
    /// Declared export names, excluding `"default"` (added for every
    /// module).
    const NAMES: &'static [&'static str];
    /// Populates the module's exports on `def`.
    fn evaluate_raw<'js>(ctx: &Ctx<'js>, def: std::ptr::NonNull<qjs::JSModuleDef>) -> Result<()>;
}

/// Raw C-module eval callback: QuickJS hands us the live def pointer.
unsafe extern "C" fn raw_eval_fn<D: RawNodeModule>(
    ctx_ptr: *mut qjs::JSContext,
    def_ptr: *mut qjs::JSModuleDef,
) -> qjs::c_int {
    let (Some(ctx_raw), Some(def)) = (
        std::ptr::NonNull::new(ctx_ptr),
        std::ptr::NonNull::new(def_ptr),
    ) else {
        return -1;
    };
    // SAFETY: QuickJS invokes this callback on the owner thread under
    // the runtime lock with a live context; `Ctx::from_raw` duplicates
    // its reference for the callback duration (mirrors the `enter`
    // helper in `node_vm.rs`).
    let ctx = unsafe { Ctx::from_raw(ctx_raw) };
    match D::evaluate_raw(&ctx, def) {
        Ok(()) => 0,
        Err(error) => {
            let _ = rquickjs::CaughtError::from_error(&ctx, error).throw(&ctx);
            -1
        }
    }
}

/// Raw module load callback for [`declare_raw`]: creates the C module
/// and declares every export name.
unsafe extern "C" fn raw_load_fn<D: RawNodeModule>(
    ctx_ptr: *mut qjs::JSContext,
    name_ptr: *const qjs::c_char,
) -> *mut qjs::JSModuleDef {
    // SAFETY: `ctx_ptr`/`name_ptr` come from `Module::from_load_fn`'s
    // caller contract (a live context and a valid C string name).
    let def = unsafe { qjs::JS_NewCModule(ctx_ptr, name_ptr, Some(raw_eval_fn::<D>)) };
    if def.is_null() {
        return def;
    }
    for name in D::NAMES {
        if let Ok(c_name) = std::ffi::CString::new(*name) {
            // SAFETY: `def` was just created above and `c_name` is a
            // valid C string for the call duration.
            unsafe { qjs::JS_AddModuleExport(ctx_ptr, def, c_name.as_ptr()) };
        }
    }
    // SAFETY: see above.
    unsafe { qjs::JS_AddModuleExport(ctx_ptr, def, c"default".as_ptr()) };
    def
}

/// Declares a builtin module on a raw `JSModuleDef` and wraps it for
/// the loader (H3).
fn declare_raw<'js, D: RawNodeModule>(
    ctx: &Ctx<'js>,
    name: &str,
) -> Result<rquickjs::Module<'js, rquickjs::module::Declared>> {
    // SAFETY: `raw_load_fn::<D>` only creates a `JS_NewCModule` def
    // for `name` under this live context and declares `D::NAMES`.
    unsafe { rquickjs::Module::from_load_fn(ctx.clone(), name, raw_load_fn::<D>) }
}

macro_rules! node_module_def {
    ($struct_name:ident, $exports:expr, $field:ident) => {
        pub(super) struct $struct_name;

        impl RawNodeModule for $struct_name {
            const NAMES: &'static [&'static str] = $exports;

            fn evaluate_raw<'js>(
                ctx: &Ctx<'js>,
                def: std::ptr::NonNull<qjs::JSModuleDef>,
            ) -> Result<()> {
                let obj = resolve_module(ctx, "", |s| &s.$field)?;
                export_module_obj(ctx, def, $exports, obj)
            }
        }
    };
}

macro_rules! lazy_node_module_def {
    ($struct_name:ident, $specifier:expr, $exports:expr, $field:ident) => {
        pub(super) struct $struct_name;

        impl RawNodeModule for $struct_name {
            const NAMES: &'static [&'static str] = $exports;

            fn evaluate_raw<'js>(
                ctx: &Ctx<'js>,
                def: std::ptr::NonNull<qjs::JSModuleDef>,
            ) -> Result<()> {
                let obj = resolve_lazy_module(ctx, $specifier, |s| &s.$field)?;
                export_module_obj(ctx, def, $exports, obj)
            }
        }
    };
}

node_module_def!(NodePathModule, PATH_EXPORTS, path);
node_module_def!(NodePathPosixModule, PATH_EXPORTS, path_posix);
node_module_def!(NodePathWin32Module, PATH_EXPORTS, path_win32);
node_module_def!(NodeOsModule, OS_EXPORTS, os);
node_module_def!(NodeProcessModule, PROCESS_EXPORTS, process);
lazy_node_module_def!(NodeFsModule, "node:fs", FS_EXPORTS, fs);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(
    NodeFsPromisesModule,
    "node:fs/promises",
    FS_PROMISES_EXPORTS,
    fs_promises
);
lazy_node_module_def!(
    NodeChildProcessModule,
    "node:child_process",
    CHILD_PROCESS_EXPORTS,
    child_process
);
node_module_def!(NodeBufferModule, BUFFER_EXPORTS, buffer);
node_module_def!(NodeUrlModule, URL_EXPORTS, url);
node_module_def!(NodeCryptoModule, CRYPTO_EXPORTS, crypto);
node_module_def!(NodeEventsModule, EVENTS_EXPORTS, events);
node_module_def!(NodeUtilModule, UTIL_EXPORTS, util);
pub(super) struct NodeSysModule;

impl RawNodeModule for NodeSysModule {
    const NAMES: &'static [&'static str] = UTIL_EXPORTS;

    fn evaluate_raw<'js>(ctx: &Ctx<'js>, def: std::ptr::NonNull<qjs::JSModuleDef>) -> Result<()> {
        // Route through the JS builtin lookup so the one-shot DEP0025
        // deprecation warning fires exactly as on the other engines
        // (NSYS-07); the shared util object itself comes from state.
        if let Ok(get_builtin) = process_get_builtin(ctx) {
            let _: Value<'_> = get_builtin.call(("node:sys",))?;
        }
        let obj = resolve_module(ctx, "", |s| &s.util)?;
        export_module_obj(ctx, def, UTIL_EXPORTS, obj)
    }
}
node_module_def!(NodeUtilTypesModule, UTIL_TYPES_EXPORTS, util_types);
lazy_node_module_def!(NodeAssertModule, "node:assert", ASSERT_EXPORTS, assert);
lazy_node_module_def!(
    NodeAssertStrictModule,
    "node:assert/strict",
    ASSERT_EXPORTS,
    assert_strict
);
#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
node_module_def!(NodeTimersModule, TIMERS_EXPORTS, timers);
#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
node_module_def!(
    NodeTimersPromisesModule,
    TIMERS_PROMISES_EXPORTS,
    timers_promises
);
lazy_node_module_def!(NodeStreamModule, "node:stream", STREAM_EXPORTS, stream);
lazy_node_module_def!(
    NodeStreamPromisesModule,
    "node:stream/promises",
    STREAM_PROMISES_EXPORTS,
    stream_promises
);
node_module_def!(NodeStreamWebModule, STREAM_WEB_EXPORTS, stream_web);
lazy_node_module_def!(
    NodeStreamConsumersModule,
    "node:stream/consumers",
    STREAM_CONSUMERS_EXPORTS,
    stream_consumers
);
lazy_node_module_def!(
    NodeStringDecoderModule,
    "node:string_decoder",
    STRING_DECODER_EXPORTS,
    string_decoder
);
lazy_node_module_def!(
    NodeQuerystringModule,
    "node:querystring",
    QUERYSTRING_EXPORTS,
    querystring
);
lazy_node_module_def!(NodeZlibModule, "node:zlib", ZLIB_EXPORTS, zlib);
lazy_node_module_def!(
    NodeDiagnosticsChannelModule,
    "node:diagnostics_channel",
    DIAGNOSTICS_CHANNEL_EXPORTS,
    diagnostics_channel
);
node_module_def!(NodePerfHooksModule, PERF_HOOKS_EXPORTS, perf_hooks);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeNetModule, "node:net", NET_EXPORTS, net);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeTlsModule, "node:tls", TLS_EXPORTS, tls);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeDnsModule, "node:dns", DNS_EXPORTS, dns);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(
    NodeDnsPromisesModule,
    "node:dns/promises",
    DNS_PROMISES_EXPORTS,
    dns_promises
);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeHttpModule, "node:http", HTTP_EXPORTS, http);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeHttpsModule, "node:https", HTTPS_EXPORTS, https);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeHttp2Module, "node:http2", HTTP2_EXPORTS, http2);
lazy_node_module_def!(NodeTtyModule, "node:tty", TTY_EXPORTS, tty);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(
    NodeDgramModule,
    "node:dgram",
    &["createSocket", "Socket"],
    dgram
);
lazy_node_module_def!(NodeModuleModule, "node:module", MODULE_EXPORTS, module);
pub(super) struct NodeConsoleModule;

impl RawNodeModule for NodeConsoleModule {
    const NAMES: &'static [&'static str] = CONSOLE_EXPORTS;

    fn evaluate_raw<'js>(ctx: &Ctx<'js>, def: std::ptr::NonNull<qjs::JSModuleDef>) -> Result<()> {
        // The lazy group already copied missing methods onto the bootstrap
        // console. Do not read mutable `globalThis.console` at import time.
        let obj = resolve_lazy_module(ctx, "node:console", |s| &s.console)?;
        for name in CONSOLE_EXPORTS {
            let value: Value<'js> = obj.get(*name)?;
            set_module_export(ctx, def, name, value)?;
        }
        set_module_export(ctx, def, "default", obj.into_value())?;
        Ok(())
    }
}
lazy_node_module_def!(
    NodeReadlineModule,
    "node:readline",
    READLINE_EXPORTS,
    readline
);
lazy_node_module_def!(
    NodeReadlinePromisesModule,
    "node:readline/promises",
    READLINE_PROMISES_EXPORTS,
    readline_promises
);
lazy_node_module_def!(NodeSeaModule, "node:sea", SEA_EXPORTS, sea);
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
lazy_node_module_def!(NodeQuicModule, "node:quic", QUIC_EXPORTS, quic);
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
lazy_node_module_def!(NodeFfiModule, "node:ffi", FFI_EXPORTS, ffi);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeReplModule, "node:repl", REPL_EXPORTS, repl);
node_module_def!(NodeAsyncHooksModule, ASYNC_HOOKS_EXPORTS, async_hooks);
lazy_node_module_def!(
    NodeConstantsModule,
    "node:constants",
    CONSTANTS_EXPORTS,
    constants
);
lazy_node_module_def!(NodeV8Module, "node:v8", V8_NODE_EXPORTS, v8);
#[cfg(not(target_arch = "wasm32"))]
lazy_node_module_def!(NodeVmModule, "node:vm", VM_EXPORTS, vm);
lazy_node_module_def!(
    NodePunycodeModule,
    "node:punycode",
    PUNYCODE_EXPORTS,
    punycode
);
lazy_node_module_def!(NodeTestModule, "node:test", TEST_EXPORTS, node_test);
lazy_node_module_def!(
    NodeTestReportersModule,
    "node:test/reporters",
    TEST_REPORTERS_EXPORTS,
    test_reporters
);
lazy_node_module_def!(
    NodeWorkerThreadsModule,
    "node:worker_threads",
    WORKER_THREADS_EXPORTS,
    worker_threads
);
#[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
lazy_node_module_def!(NodeSqliteModule, "node:sqlite", SQLITE_EXPORTS, sqlite);

pub(super) fn declare_module<'js>(
    ctx: &Ctx<'js>,
    canonical: &str,
) -> Result<rquickjs::Module<'js, rquickjs::module::Declared>> {
    match canonical {
        "node:path" => declare_raw::<NodePathModule>(ctx, canonical),
        "node:path/posix" => declare_raw::<NodePathPosixModule>(ctx, canonical),
        "node:path/win32" => declare_raw::<NodePathWin32Module>(ctx, canonical),
        "node:os" => declare_raw::<NodeOsModule>(ctx, canonical),
        "node:process" => declare_raw::<NodeProcessModule>(ctx, canonical),
        "node:fs" => declare_raw::<NodeFsModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:fs/promises" => declare_raw::<NodeFsPromisesModule>(ctx, canonical),
        "node:child_process" => declare_raw::<NodeChildProcessModule>(ctx, canonical),
        "node:buffer" => declare_raw::<NodeBufferModule>(ctx, canonical),
        "node:url" => declare_raw::<NodeUrlModule>(ctx, canonical),
        "node:crypto" => declare_raw::<NodeCryptoModule>(ctx, canonical),
        "node:events" => declare_raw::<NodeEventsModule>(ctx, canonical),
        "node:util" => declare_raw::<NodeUtilModule>(ctx, canonical),
        "node:sys" => declare_raw::<NodeSysModule>(ctx, canonical),
        "node:util/types" => declare_raw::<NodeUtilTypesModule>(ctx, canonical),
        "node:assert" => declare_raw::<NodeAssertModule>(ctx, canonical),
        "node:assert/strict" => declare_raw::<NodeAssertStrictModule>(ctx, canonical),
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        "node:timers" => declare_raw::<NodeTimersModule>(ctx, canonical),
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        "node:timers/promises" => declare_raw::<NodeTimersPromisesModule>(ctx, canonical),
        "node:stream" => declare_raw::<NodeStreamModule>(ctx, canonical),
        "node:stream/promises" => declare_raw::<NodeStreamPromisesModule>(ctx, canonical),
        "node:stream/web" => declare_raw::<NodeStreamWebModule>(ctx, canonical),
        "node:stream/consumers" => declare_raw::<NodeStreamConsumersModule>(ctx, canonical),
        "node:string_decoder" => declare_raw::<NodeStringDecoderModule>(ctx, canonical),
        "node:querystring" => declare_raw::<NodeQuerystringModule>(ctx, canonical),
        "node:zlib" => declare_raw::<NodeZlibModule>(ctx, canonical),
        "node:diagnostics_channel" => declare_raw::<NodeDiagnosticsChannelModule>(ctx, canonical),
        "node:perf_hooks" => declare_raw::<NodePerfHooksModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:net" => declare_raw::<NodeNetModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:tls" => declare_raw::<NodeTlsModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:dns" => declare_raw::<NodeDnsModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:dns/promises" => declare_raw::<NodeDnsPromisesModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:http" => declare_raw::<NodeHttpModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:https" => declare_raw::<NodeHttpsModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:http2" => declare_raw::<NodeHttp2Module>(ctx, canonical),
        "node:tty" => declare_raw::<NodeTtyModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:dgram" => declare_raw::<NodeDgramModule>(ctx, canonical),
        "node:module" => declare_raw::<NodeModuleModule>(ctx, canonical),
        "node:console" => declare_raw::<NodeConsoleModule>(ctx, canonical),
        "node:readline" => declare_raw::<NodeReadlineModule>(ctx, canonical),
        "node:readline/promises" => declare_raw::<NodeReadlinePromisesModule>(ctx, canonical),
        "node:sea" => declare_raw::<NodeSeaModule>(ctx, canonical),
        #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
        "node:quic" => declare_raw::<NodeQuicModule>(ctx, canonical),
        #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
        "node:ffi" => declare_raw::<NodeFfiModule>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:repl" => declare_raw::<NodeReplModule>(ctx, canonical),
        "node:async_hooks" => declare_raw::<NodeAsyncHooksModule>(ctx, canonical),
        "node:constants" => declare_raw::<NodeConstantsModule>(ctx, canonical),
        "node:v8" => declare_raw::<NodeV8Module>(ctx, canonical),
        #[cfg(not(target_arch = "wasm32"))]
        "node:vm" => declare_raw::<NodeVmModule>(ctx, canonical),
        "node:punycode" => declare_raw::<NodePunycodeModule>(ctx, canonical),
        "node:test" => declare_raw::<NodeTestModule>(ctx, canonical),
        "node:test/reporters" => declare_raw::<NodeTestReportersModule>(ctx, canonical),
        "node:worker_threads" => declare_raw::<NodeWorkerThreadsModule>(ctx, canonical),
        #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
        "node:sqlite" => declare_raw::<NodeSqliteModule>(ctx, canonical),
        _ => Err(rquickjs::Error::new_loading_message(
            canonical,
            "Node.js built-in module is not implemented",
        )),
    }
}
