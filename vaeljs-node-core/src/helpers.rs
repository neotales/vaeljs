//! Shared cross-runtime helpers and embedded JS module factory for `node:*` wiring.

use std::fs;
use std::io;
use std::path::PathBuf;

use vaeljs_std::crypto::envelope::random_bytes;
use vaeljs_std::fs::{FsError, FsErrorCode};

use crate::error::{NodeCoreError, NodeCoreErrorCode, map_io_error};

macro_rules! build_node_compat_factory {
    ($v8_net_section:expr) => {
        concat!(
            "(host) => {\n",
            include_str!("node_compat.js"),
            "\n",
            include_str!("js/events.js"),
            "\n",
            include_str!("js/worker_threads.js"),
            "\n",
            include_str!("js/querystring.js"),
            "\n",
            include_str!("js/url.js"),
            "\n",
            include_str!("js/string_decoder.js"),
            "\n",
            include_str!("js/stream.js"),
            "\n",
            include_str!("js/child_process.js"),
            "\n",
            include_str!("js/stream_web.js"),
            "\n",
            include_str!("js/timers.js"),
            "\n",
            include_str!("js/util.js"),
            "\n",
            include_str!("js/assert.js"),
            "\n",
            include_str!("js/zlib.js"),
            "\n",
            include_str!("js/async_hooks.js"),
            "\n",
            include_str!("js/diagnostics_channel.js"),
            "\n",
            include_str!("js/perf_hooks.js"),
            "\n",
            include_str!("js/module.js"),
            "\n",
            include_str!("js/console.js"),
            "\n",
            $v8_net_section,
            "\n",
            include_str!("js/tty.js"),
            "\n",
            include_str!("js/readline.js"),
            "\n",
            include_str!("js/constants.js"),
            "\n",
            include_str!("js/v8.js"),
            "\n",
            include_str!("js/web_fetch.js"),
            "\n",
            r#"
    const result = {
        "node:path": pathMod,
        "node:path/posix": pathPosix,
        "node:path/win32": pathWin32,
        "node:os": osMod,
        "node:process": processMod,
        "node:fs": fsMod,
        "node:child_process": childProcessMod,
        "node:buffer": bufferMod,
        "node:url": urlMod,
        "node:crypto": cryptoMod,
        "node:events": eventsMod,
        "node:util": utilMod,
        "node:util/types": utilTypesMod,
        "node:assert": assertCallable,
        "node:assert/strict": assertStrictCallable,
        "node:stream": streamMod,
        "node:stream/promises": streamPromisesMod,
        "node:stream/web": streamWebMod,
        "node:stream/consumers": streamConsumersMod,
        "node:string_decoder": stringDecoderMod,
        "node:querystring": querystringMod,
        "node:zlib": zlibMod,
        "node:diagnostics_channel": diagnosticsChannelMod,
        "node:perf_hooks": perfHooksMod,
        "node:tty": ttyMod,
        "node:module": moduleMod,
        "node:console": consoleMod,
        "node:constants": constantsMod,
        "node:v8": v8Mod,
        "node:worker_threads": workerThreadsMod,
    };
    if (hasFsPromises) {
        result["node:fs/promises"] = fsPromisesMod;
    }
    if (hasTimers) {
        result["node:timers"] = timersMod;
        result["node:timers/promises"] = timersPromisesMod;
    }
    result["node:readline"] = readlineMod;
    result["node:readline/promises"] = readlinePromisesMod;
    result["node:async_hooks"] = asyncHooksMod;
    if (isV8) {
        result["node:net"] = netMod;
        result["node:tls"] = tlsMod;
        result["node:http"] = httpMod;
        result["node:https"] = httpsMod;
        if (http2Mod !== null) {
            result["node:http2"] = http2Mod;
        }
        result["node:dns"] = dnsMod;
        result["node:dns/promises"] = dnsPromisesMod;
    }
    // Captured before any guest code can replace them. The public
    // `process.getBuiltinModule` is the authorization table for the root
    // `require`; a late `Object.prototype.hasOwnProperty.call` or a mutable
    // `String.prototype.startsWith` could otherwise let guest state widen or
    // substitute the lookup.
    {
        const hasOwnIntrinsic = Object.hasOwn;
        const startsWithIntrinsic = String.prototype.startsWith;
        const reflectApplyIntrinsic = Reflect.apply;
        processMod.getBuiltinModule = function getBuiltinModule(specifier) {
            if (typeof specifier !== "string") return undefined;
            const key = reflectApplyIntrinsic(startsWithIntrinsic, specifier, ["node:"])
                ? specifier
                : "node:" + specifier;
            if (!reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [result, key])) return undefined;
            return result[key];
        };
    }
    {
        const webGlobalsBag = Object.freeze({
            Crypto,
            SubtleCrypto,
            CryptoKey,
            File: webFetchExports.File,
            FormData: webFetchExports.FormData,
            Headers: webFetchExports.Headers,
            Request: webFetchExports.Request,
            Response: webFetchExports.Response,
            fetch: webFetchExports.fetch,
            bindAbort: webFetchExports.bindAbort,
            getBlobState,
            getFileState,
            createBlobFromPrivateBytes,
            createFileFromPrivateBytes,
        });
        Object.defineProperty(result, "__vaelWebGlobals", {
            value: webGlobalsBag,
            enumerable: false,
            configurable: true,
            writable: false,
        });
    }
    return result;
}
"#,
        )
    };
}

/// Shared ECMAScript factory source constructing all `node:*` built-in module
/// objects from engine-supplied host primitives (`host`).
///
/// Evaluated once per runtime context in both `vaeljs-core` (V8) and
/// `vaeljs-lite-core` (QuickJS) when `node-compat` is enabled. Installs nothing
/// onto the global object.
///
/// # Tier 2 Host Callbacks
///
/// In addition to the Tier 1 `host.*` callbacks, runtimes wire the following
/// callbacks for the 14 Tier 2 `node:*` modules:
///
/// ## Shared (V8 & Lite)
/// - `host.ttyIsatty(fd: number) -> boolean`: Delegates to [`crate::tty::isatty`].
///
/// ## V8-Only Optional TTY & Async Hooks
/// - `host.ttyWindowSize?(fd: number) -> [number, number] | null`: Terminal `(columns, rows)`.
/// - `host.ttySetRawMode?(fd: number, raw: boolean) -> void`: Configures raw terminal mode.
/// - `host.asyncContextHook?(hooks: { capture: () => any, restore: (state: any) => any }) -> void`:
///   Optional native V8 Promise/continuation context hook; when omitted, `node:async_hooks`
///   falls back to `Promise.prototype.then`, `process.nextTick`, and `node:timers` wrapping.
///
/// ## V8-Only Net (`node:net`)
/// - `host.netIsIP(input: string) -> number`: Delegates to [`crate::net::is_ip`] (`0 | 4 | 6`).
/// - `host.netIpInSubnet(ip: string, net: string, prefix: number) -> boolean`: Delegates to [`crate::net::ip_in_subnet`].
/// - `host.netIpInRange(ip: string, start: string, end: string) -> boolean`: Delegates to [`crate::net::ip_in_range`].
/// - `host.netTcpConnect(host: string, port: number, options?: object) -> Promise<number>`: Opens TCP socket, returning `socketId`.
/// - `host.netUnixConnect(path: string) -> Promise<number>`: Opens Unix domain socket, returning `socketId`.
/// - `host.netSocketRead(socketId: number) -> Promise<Uint8Array | null>`: Reads next chunk or `null` on EOF.
/// - `host.netSocketWrite(socketId: number, data: Uint8Array) -> Promise<number>`: Writes bytes, returning count written.
/// - `host.netSocketEnd(socketId: number) -> Promise<void>`: Half-closes the write half of the socket.
/// - `host.netSocketDestroy(socketId: number) -> void`: Immediately closes/aborts the socket.
/// - `host.netSocketSetNoDelay(socketId: number, noDelay: boolean) -> void`: Toggles `TCP_NODELAY`.
/// - `host.netSocketSetKeepAlive(socketId: number, enable: boolean, initialDelayMs: number) -> void`: Configures TCP keepalive.
/// - `host.netSocketAddress(socketId: number) -> { localAddress?, localPort?, localFamily?, remoteAddress?, remotePort?, remoteFamily? }`.
/// - `host.netSocketRef?(socketId: number) -> void` / `host.netSocketUnref?(socketId: number) -> void`.
/// - `host.netTcpListen(host: string, port: number, backlog: number, options?: { ipv6Only?: boolean }) -> Promise<number>`: Binds TCP listener, returning `serverId`.
/// - `host.netUnixListen(path: string, backlog: number) -> Promise<number>`: Binds Unix domain listener, returning `serverId`.
/// - `host.netServerAccept(serverId: number) -> Promise<number | null>`: Accepts next connection `socketId`, or `null` when closed.
/// - `host.netServerClose(serverId: number) -> void`: Closes listener and unblocks pending accept.
/// - `host.netServerAddress(serverId: number) -> { address: string, family: string, port: number } | string | null`.
/// - `host.netServerRef?(serverId: number) -> void` / `host.netServerUnref?(serverId: number) -> void`.
///
/// ## V8-Only TLS (`node:tls`)
/// - `host.tlsRootCertificates() -> string[]`: PEM-encoded trusted root CAs.
/// - `host.tlsConnect(host: string, port: number, options: object) -> Promise<number>`: Establishes TLS connection, returning `tlsId`.
/// - `host.tlsUpgrade?(socketId: number, options: object) -> Promise<number>`: Optional TLS upgrade over existing TCP `socketId`.
/// - `host.tlsListen(host: string, port: number, backlog: number, options: object) -> Promise<number>`: Binds TLS listener, returning `tlsServerId`.
/// - `host.tlsAccept(tlsServerId: number) -> Promise<number | null>`: Accepts TLS connection `tlsId`, or `null` when closed.
/// - `host.tlsRead(tlsId: number) -> Promise<Uint8Array | null>`: Reads decrypted bytes or `null` on EOF.
/// - `host.tlsWrite(tlsId: number, data: Uint8Array) -> Promise<number>`: Encrypts and writes bytes.
/// - `host.tlsClose(tlsId: number) -> void`: Closes TLS session.
/// - `host.tlsServerClose(tlsServerId: number) -> void`: Closes TLS listener.
/// - `host.tlsGetPeerCertificate?(tlsId: number) -> object | null`: Returns peer certificate metadata.
/// - `host.tlsGetAlpnProtocol?(tlsId: number) -> string | false`: Returns negotiated ALPN protocol.
/// - `host.tlsGetProtocol?(tlsId: number) -> string | null`: Returns negotiated TLS version string.
/// - `host.tlsSocketAddress?(tlsId: number) -> { localAddress?, localPort?, localFamily?, remoteAddress?, remotePort?, remoteFamily? }`.
/// - `host.tlsServerAddress?(tlsServerId: number) -> { address: string, family: string, port: number } | null`.
///
/// ## V8-Only DNS (`node:dns` & `node:dns/promises`)
/// - `host.dnsLookup(hostname: string, options: { family?: number, hints?: number, all?: boolean, order?: string }) -> Promise<Array<{ address: string, family: number }>>`: OS resolver lookup.
/// - `host.dnsLookupService(address: string, port: number) -> Promise<{ hostname: string, service: string }>`: Reverse host/service lookup.
/// - `host.dnsUdpQuery(hostname: string, rrtype: string, servers?: string[]) -> Promise<Array<any>>`: Wire DNS query backed by [`crate::net::build_dns_query`] and [`crate::net::parse_dns_response`].
/// - `host.dnsGetServers?() -> string[]`: Optional host DNS server list.
///
/// ## V8-Only HTTP/2 (`node:http2`, optional `node-http2` backend)
/// - `host.http2Connect(authority: string, options: object) -> Promise<{ id, authority, scheme, encrypted, alpnProtocol?, protocol?, remoteAddress?, remotePort?, localAddress?, localPort? }>`: Opens h2c or TLS, requires the peer to negotiate `h2`, and normalizes PEM buffers before the native call.
/// - `host.http2SessionNext(sessionId: number) -> Promise<object | null>`: Yields `goaway`, `error`, or `close` session events; `null` ends the pump.
/// - `host.http2SessionPing(sessionId: number) -> Promise<number>`: Sends an opaque PING and resolves the round-trip milliseconds.
/// - `host.http2SessionClose(sessionId: number) -> Promise<void>` / `host.http2SessionDestroy(sessionId: number) -> Promise<void>`: Gracefully drain or immediately tear down a session.
/// - `host.http2Request(sessionId: number, headers: [string, string][], sensitive: string[], endStream: boolean) -> Promise<number>`: Sends validated request headers and resolves the HTTP/2 stream id.
/// - `host.http2StreamNext(sessionId: number, streamId: number) -> Promise<object>`: Yields `headers`, `response`, `data`, `trailers`, `end`, `reset`, or `error`; a discarded stream rejects with `ERR_HTTP2_STREAM_CANCEL` instead of looking like clean EOF.
/// - `host.http2StreamWrite(sessionId: number, streamId: number, data: Uint8Array) -> Promise<number>` / `host.http2StreamEnd` / `host.http2StreamClose(sessionId, streamId, code)`: Bounded request-body and RST_STREAM controls. Write budget is reserved before the native copy.
/// - `host.http2StreamConsume(sessionId: number, streamId: number, bytes: number) -> Promise<void>`: Releases HTTP/2 receive credit only after JS consumes data.
/// - `host.http2StreamRelease(sessionId: number, streamId: number) -> Promise<void>`: Drops consume/finished bookkeeping for a terminal stream.
pub const NODE_COMPAT_FACTORY_SOURCE: &str = build_node_compat_factory!(concat!(
    include_str!("js/net.js"),
    "\n",
    include_str!("js/tls.js"),
    "\n",
    include_str!("js/http.js"),
    "\n",
    include_str!("js/https.js"),
    "\n",
    include_str!("js/http2.js"),
    "\n",
    include_str!("js/dns.js"),
));

/// QuickJS / Lite variant of [`NODE_COMPAT_FACTORY_SOURCE`] omitting V8-only
/// networking modules (`node:net`, `node:tls`, `node:http`, `node:https`,
/// `node:http2`, `node:dns`, `node:dns/promises`) so low-memory QuickJS
/// runtimes do not parse or retain dead V8 networking code (~260 KiB).
pub const NODE_COMPAT_LITE_FACTORY_SOURCE: &str = build_node_compat_factory!(
    "const netMod = null, tlsMod = null, httpMod = null, httpsMod = null, http2Mod = null, dnsMod = null, dnsPromisesMod = null;"
);

/// Named installer that copies default Web / WinterCG globals onto `globalThis`.
///
/// The source is a function declaration, `function installWebGlobals(nodeModules)`,
/// not a bare arrow expression. Call sites must invoke it as
/// `({factory})(root)` so the declaration is a called function expression and
/// CodeQL `js/useless-expression` stays quiet.
///
/// Installed by default whenever `node-compat` is enabled (including inside
/// `node:worker_threads` workers). Does not install Node-only globals
/// (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`).
pub const WEB_GLOBALS_INSTALL_SOURCE: &str = include_str!("js/web_globals.js");

/// Named installer that copies opt-in Node.js globals onto `globalThis`.
///
/// The source is a function declaration, `function installNodeGlobals(nodeModules)`,
/// not a bare arrow expression. Call sites must invoke it as
/// `({factory})(root)` so the declaration is a called function expression and
/// CodeQL `js/useless-expression` stays quiet. Evaluating this script without
/// calling it installs nothing.
///
/// The default runtime never evaluates it. When it does run (`--node-globals`),
/// it installs `global`, `process`, `Buffer`, `setImmediate`, and
/// `clearImmediate` without leaving helper bindings on `globalThis`.
pub const NODE_GLOBALS_INSTALL_SOURCE: &str = include_str!("js/node_globals.js");

/// Shared CommonJS runtime evaluated by both engines for confined `npm:`
/// `require()` and the Phase 2b local entrypoint.
///
/// This is not part of [`NODE_COMPAT_FACTORY_SOURCE`]. The factory stays free
/// of `globalThis`. Injected `Buffer`, `process`, `global`, and timers are
/// formal parameters of an outer factory. The module function's formal
/// parameters are only `exports`, `require`, `module`, `__filename`, and
/// `__dirname`, so a package may redeclare those names with `const`. This
/// script does not install them on `globalThis`.
///
/// # Host contract
///
/// The factory is `(cjsHost, getBuiltinModule) => runtime`.
///
/// - `cjsHost.resolveCjs(parentId, specifier)` returns
///   `{ kind: "builtin" | "cjs" | "json", id, dirname? }`.
///   `builtin.id` is canonical `node:...`. Unshipped builtins and
///   `ERR_REQUIRE_ESM` are thrown by the host (or, for a builtin the predicate
///   accepted but this isolate did not ship, by this script as `ERR_UNSUPPORTED`).
/// - `cjsHost.loadCjsSource(id)` returns a UTF-8 string. The Rust side caps
///   the read at 16 MiB.
/// - `cjsHost.canCreateRequire(filename, engineStack)` returns
///   `{ allowed, parentId?, dirname? }`. `allowed: false` means this caller
///   cannot `require` that filename. `engineStack` is the boot-captured
///   intrinsic stack string. V8 ignores it and reads the native stack.
/// - `getBuiltinModule` is `process.getBuiltinModule`. Missing modules yield
///   `undefined`; the wrapper then passes `undefined` for that binding.
pub const NPM_CJS_RUNTIME_SOURCE: &str = include_str!("js/npm_cjs.js");

/// Locked internal specifier for the shared CommonJS runtime.
///
/// Resolvable only from an `npm://` referrer. It is not a `vael:` builtin and
/// must not appear in `module.builtinModules`. The module exports `requireNpm`
/// only. `run_cjs_file` calls the isolate runtime object directly and does not
/// import this specifier.
pub const NPM_CJS_RUNTIME_SPECIFIER: &str = "vael-npm-cjs:runtime";

/// Former internal referrer. Not an allowlist. Kept so existing embeds that
/// name the constant still compile; the runtime no longer accepts it.
pub const NPM_CJS_RUNNER_SPECIFIER: &str = "vael-npm-cjs:runner";

/// Default maximum file size read by `node:fs` `readFileSync` / `promises.readFile` (`64 MiB`).
pub const DEFAULT_MAX_FS_READ_BYTES: u64 = 64 * 1024 * 1024;

const MKDTEMP_ATTEMPTS: usize = 16;
const MKDTEMP_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// Creates a unique temporary directory whose path starts with `prefix` + 6 random
/// ASCII characters, matching `fs.mkdtempSync(prefix)`.
///
/// Requires the parent directory of `prefix` to exist. On Unix, creates the
/// directory with `0o700` permissions.
pub fn mkdtemp(prefix: &str) -> Result<PathBuf, NodeCoreError> {
    if prefix.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkdtemp prefix must not be empty",
        });
    }
    if prefix.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkdtemp prefix must not contain a NUL byte",
        });
    }

    for _ in 0..MKDTEMP_ATTEMPTS {
        let entropy = random_bytes(6).map_err(|_| NodeCoreError::Unavailable {
            reason: "operating system random number generator failed",
        })?;
        let mut candidate = String::with_capacity(prefix.len() + 6);
        candidate.push_str(prefix);
        for byte in entropy {
            let idx = usize::from(byte) % MKDTEMP_ALPHABET.len();
            candidate.push(char::from(MKDTEMP_ALPHABET[idx]));
        }
        let path = PathBuf::from(&candidate);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io_error("create temporary directory", err)),
        }
    }

    Err(NodeCoreError::Io {
        context: "create temporary directory",
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate a unique temporary directory",
        ),
    })
}

/// Generates a lowercase RFC 9562 version 4 UUID from the OS CSPRNG.
pub fn random_uuid() -> Result<String, NodeCoreError> {
    let mut bytes = random_bytes(16).map_err(|_| NodeCoreError::Unavailable {
        reason: "operating system random number generator failed",
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(36);
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    Ok(out)
}

/// Compares two equal-length byte slices in constant time.
///
/// Returns `Err(NodeCoreError::InvalidInput)` if `a.len() != b.len()` (bindings
/// map this to `RangeError` to match Node.js `crypto.timingSafeEqual`).
pub fn timing_safe_equal(a: &[u8], b: &[u8]) -> Result<bool, NodeCoreError> {
    if a.len() != b.len() {
        return Err(NodeCoreError::InvalidInput {
            reason: "Input buffers must have the same byte length",
        });
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    Ok(std::hint::black_box(diff) == 0)
}

/// Maps a [`FsErrorCode`] to a standard Node.js / POSIX error code string.
#[must_use]
pub const fn fs_error_code_str(err: &FsError) -> &'static str {
    match err.code() {
        FsErrorCode::NotFound => "ENOENT",
        FsErrorCode::AlreadyExists => "EEXIST",
        FsErrorCode::PermissionDenied => "EACCES",
        FsErrorCode::IsADirectory => "EISDIR",
        FsErrorCode::NotADirectory => "ENOTDIR",
        FsErrorCode::DirectoryNotEmpty => "ENOTEMPTY",
        FsErrorCode::InvalidPath | FsErrorCode::InvalidArgument | FsErrorCode::InvalidUtf8 => {
            "EINVAL"
        }
        FsErrorCode::TooLarge => "ERR_FS_FILE_TOO_LARGE",
        _ => "EIO",
    }
}

/// Maps a [`NodeCoreErrorCode`] to a standard Node.js / POSIX error code string.
#[must_use]
pub const fn node_error_code_str(err: &NodeCoreError) -> &'static str {
    match err {
        NodeCoreError::Fs(fs_err) => fs_error_code_str(fs_err),
        _ => match err.code() {
            NodeCoreErrorCode::NotFound => "ENOENT",
            NodeCoreErrorCode::PermissionDenied => "EACCES",
            NodeCoreErrorCode::InvalidUrl => "ERR_INVALID_URL",
            NodeCoreErrorCode::InvalidInput
            | NodeCoreErrorCode::InvalidPath
            | NodeCoreErrorCode::InvalidEncoding
            | NodeCoreErrorCode::InvalidUtf8 => "EINVAL",
            NodeCoreErrorCode::InputTooLarge => "ERR_OUT_OF_RANGE",
            NodeCoreErrorCode::Unavailable => "ERR_UNAVAILABLE",
            NodeCoreErrorCode::Io | NodeCoreErrorCode::ProcessError | NodeCoreErrorCode::Fs => {
                "EIO"
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mkdtemp_creates_unique_dir_and_validates_prefix() {
        assert_eq!(
            mkdtemp("").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        assert_eq!(
            mkdtemp("bad\0prefix").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        let base = tempfile::tempdir().unwrap();
        let prefix = base.path().join("node-tmp-");
        let created = mkdtemp(prefix.to_str().unwrap()).unwrap();
        assert!(created.is_dir());
        assert!(
            created
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("node-tmp-")
        );
    }

    #[test]
    fn random_uuid_has_v4_format_and_timing_safe_equal_works() {
        let u1 = random_uuid().unwrap();
        let u2 = random_uuid().unwrap();
        assert_eq!(u1.len(), 36);
        assert_ne!(u1, u2);
        assert_eq!(&u1[14..15], "4");
        assert!(matches!(&u1[19..20], "8" | "9" | "a" | "b"));

        assert!(timing_safe_equal(b"secret", b"secret").unwrap());
        assert!(!timing_safe_equal(b"secret", b"secreT").unwrap());
        assert!(timing_safe_equal(b"", b"").unwrap());
        assert_eq!(
            timing_safe_equal(b"abc", b"ab").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn node_compat_factory_source_registers_all_modules_without_globals() {
        let src = NODE_COMPAT_FACTORY_SOURCE.trim();
        assert!(src.starts_with("(host) =>"));
        assert!(src.ends_with('}'));
        assert!(!src.contains("globalThis"));
        assert!(!NPM_CJS_RUNTIME_SOURCE.trim().is_empty());
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("requireNpm"));
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("allowFacade"));
        assert!(!NPM_CJS_RUNTIME_SOURCE.contains("requireNpmJson"));
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("createRequireForParent"));
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("runLocalCjsFile"));
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("MAX_REQUIRE_DEPTH = 64"));
        assert!(!NPM_CJS_RUNTIME_SOURCE.contains("globalThis.Buffer"));
        assert!(!NPM_CJS_RUNTIME_SOURCE.contains("globalThis.process"));
        assert!(!NPM_CJS_RUNTIME_SOURCE.contains("globalThis.setTimeout"));
        assert!(
            NPM_CJS_RUNTIME_SOURCE
                .contains("return function (exports, require, module, __filename, __dirname)")
        );
        assert!(NPM_CJS_RUNTIME_SOURCE.contains("//# sourceURL="));
        assert!(
            !NPM_CJS_RUNTIME_SOURCE.contains("\"__dirname\",\n            \"Buffer\""),
            "Buffer must not be a formal parameter of the module function"
        );
        let buffer_src = include_str!("node_compat.js");
        for name in [
            "poolSize",
            "from",
            "alloc",
            "allocUnsafe",
            "allocUnsafeSlow",
            "concat",
            "isBuffer",
            "isEncoding",
            "byteLength",
            "compare",
            "copyBytesFrom",
        ] {
            assert!(
                buffer_src.contains(&format!("defineEnumerableData(Buffer, \"{name}\"")),
                "Buffer.{name} must be an own enumerable data property"
            );
        }
        assert!(buffer_src.contains("enumerable: true"));
        assert!(buffer_src.contains("writable: true"));
        for specifier in crate::canonical::SUPPORTED_NODE_MODULES {
            assert!(
                src.contains(&format!("\"{specifier}\"")),
                "factory source missing {specifier}"
            );
        }
        for specifier in crate::canonical::SUPPORTED_LITE_NODE_MODULES {
            assert!(
                src.contains(&format!("\"{specifier}\"")),
                "factory source missing Lite specifier {specifier}"
            );
            assert!(
                NODE_COMPAT_LITE_FACTORY_SOURCE.contains(&format!("\"{specifier}\"")),
                "lite factory source missing Lite specifier {specifier}"
            );
        }
        let lite_src = NODE_COMPAT_LITE_FACTORY_SOURCE.trim();
        assert!(lite_src.starts_with("(host) =>"));
        assert!(lite_src.ends_with('}'));
        assert!(!lite_src.contains("globalThis"));
    }

    #[test]
    fn node_compat_factory_source_contains_all_tier2_exports() {
        let tier2_checks: &[(&str, &[&str])] = &[
            (
                include_str!("js/diagnostics_channel.js"),
                &[
                    "Channel",
                    "TracingChannel",
                    "channel",
                    "hasSubscribers",
                    "subscribe",
                    "unsubscribe",
                    "tracingChannel",
                ],
            ),
            (
                include_str!("js/perf_hooks.js"),
                &[
                    "PerformanceEntry",
                    "PerformanceMark",
                    "PerformanceMeasure",
                    "PerformanceObserver",
                    "constants",
                    "performance",
                    "monitorEventLoopDelay",
                ],
            ),
            (
                include_str!("js/tty.js"),
                &["isatty", "ReadStream", "WriteStream"],
            ),
            (
                include_str!("js/module.js"),
                &[
                    "builtinModules",
                    "createRequire",
                    "findPackageJSON",
                    "isBuiltin",
                    "syncBuiltinESMExports",
                ],
            ),
            (
                include_str!("js/console.js"),
                &[
                    "Console",
                    "assert",
                    "clear",
                    "count",
                    "countReset",
                    "debug",
                    "dir",
                    "error",
                    "group",
                    "groupCollapsed",
                    "groupEnd",
                    "info",
                    "log",
                    "table",
                    "time",
                    "timeEnd",
                    "timeLog",
                    "trace",
                    "warn",
                ],
            ),
            (
                include_str!("js/net.js"),
                &[
                    "BlockList",
                    "Server",
                    "Socket",
                    "SocketAddress",
                    "connect",
                    "createConnection",
                    "createServer",
                    "getDefaultAutoSelectFamily",
                    "getDefaultAutoSelectFamilyAttemptTimeout",
                    "isIP",
                    "isIPv4",
                    "isIPv6",
                    "setDefaultAutoSelectFamily",
                    "setDefaultAutoSelectFamilyAttemptTimeout",
                ],
            ),
            (
                include_str!("js/tls.js"),
                &[
                    "DEFAULT_CIPHERS",
                    "DEFAULT_ECDH_CURVE",
                    "DEFAULT_MAX_VERSION",
                    "DEFAULT_MIN_VERSION",
                    "Server",
                    "TLSSocket",
                    "checkServerIdentity",
                    "connect",
                    "createSecureContext",
                    "createServer",
                    "getCiphers",
                    "rootCertificates",
                ],
            ),
            (
                include_str!("js/http.js"),
                &[
                    "Agent",
                    "ClientRequest",
                    "IncomingMessage",
                    "METHODS",
                    "OutgoingMessage",
                    "STATUS_CODES",
                    "Server",
                    "ServerResponse",
                    "createServer",
                    "get",
                    "globalAgent",
                    "maxHeaderSize",
                    "request",
                    "validateHeaderName",
                    "validateHeaderValue",
                ],
            ),
            (
                include_str!("js/https.js"),
                &[
                    "Agent",
                    "Server",
                    "createServer",
                    "get",
                    "globalAgent",
                    "request",
                ],
            ),
            (
                include_str!("js/dns.js"),
                &[
                    "ADDRCONFIG",
                    "ALL",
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
                    "Resolver",
                    "SERVFAIL",
                    "TIMEOUT",
                    "V4MAPPED",
                    "ADDRGETNETWORKPARAMS",
                    "getDefaultResultOrder",
                    "getServers",
                    "lookup",
                    "lookupService",
                    "promises",
                    "resolve",
                    "resolve4",
                    "resolve6",
                    "resolveAny",
                    "resolveCname",
                    "resolveMx",
                    "resolveNaptr",
                    "resolveNs",
                    "resolvePtr",
                    "resolveSoa",
                    "resolveSrv",
                    "resolveTxt",
                    "reverse",
                    "setDefaultResultOrder",
                    "setServers",
                ],
            ),
            (
                include_str!("js/readline.js"),
                &[
                    "Interface",
                    "Readline",
                    "clearLine",
                    "clearScreenDown",
                    "createInterface",
                    "cursorTo",
                    "emitKeypressEvents",
                    "moveCursor",
                    "promises",
                ],
            ),
            (
                include_str!("js/async_hooks.js"),
                &[
                    "AsyncLocalStorage",
                    "AsyncResource",
                    "createHook",
                    "executionAsyncId",
                    "triggerAsyncId",
                ],
            ),
        ];

        for (src, symbols) in tier2_checks {
            assert!(
                !src.contains("globalThis"),
                "Tier 2 JS must not reference globalThis"
            );
            for sym in *symbols {
                assert!(src.contains(sym), "Tier 2 JS source missing export {sym}");
            }
        }
    }

    #[test]
    fn web_globals_install_source_is_a_named_function() {
        let src = WEB_GLOBALS_INSTALL_SOURCE;
        assert!(
            src.starts_with("function installWebGlobals("),
            "installer must be a named function declaration, not a bare expression"
        );
        assert!(src.contains("\"use strict\""));
        assert!(!src.trim_start().starts_with('('));
        assert!(!src.trim_start().starts_with("async "));
        for name in [
            "Blob",
            "File",
            "FormData",
            "atob",
            "btoa",
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "URL",
            "URLSearchParams",
            "TextEncoder",
            "TextDecoder",
            "crypto",
            "webcrypto",
            "Crypto",
            "SubtleCrypto",
            "CryptoKey",
            "performance",
            "PerformanceEntry",
            "PerformanceMark",
            "PerformanceMeasure",
            "PerformanceObserver",
            "ReadableStream",
            "ReadableStreamDefaultController",
            "ReadableStreamDefaultReader",
            "WritableStream",
            "WritableStreamDefaultController",
            "WritableStreamDefaultWriter",
            "TransformStream",
            "TransformStreamDefaultController",
            "ByteLengthQueuingStrategy",
            "CountQueuingStrategy",
            "DOMException",
            "Event",
            "CustomEvent",
            "EventTarget",
            "AbortSignal",
            "AbortController",
            "Headers",
            "Request",
            "Response",
            "fetch",
            "queueMicrotask",
            "structuredClone",
            "defineProperty",
            "MAX_LISTENERS = 1024",
        ] {
            assert!(src.contains(name), "web globals installer missing {name}");
        }
        for node_only in [
            "setImmediate",
            "clearImmediate",
            "defineGlobal(\"global\"",
            "defineReplaceable(\"process\"",
        ] {
            assert!(
                !src.contains(node_only),
                "web globals must not install {node_only}"
            );
        }
    }

    #[test]
    fn node_globals_install_source_is_a_named_function() {
        let src = NODE_GLOBALS_INSTALL_SOURCE;
        assert!(
            src.starts_with("function installNodeGlobals("),
            "installer must be a named function declaration, not a bare expression"
        );
        assert!(src.contains("\"use strict\""));
        assert!(!src.trim_start().starts_with('('));
        assert!(!src.trim_start().starts_with("async "));
        for name in [
            "global",
            "process",
            "Buffer",
            "setImmediate",
            "clearImmediate",
            "defineProperty",
        ] {
            assert!(src.contains(name), "node globals installer missing {name}");
        }
        for web_only in [
            "TextEncoder",
            "ReadableStream",
            "DOMException",
            "structuredClone",
            "fetch",
        ] {
            assert!(
                !src.contains(web_only),
                "node globals must stay separated from {web_only}"
            );
        }
    }
}
