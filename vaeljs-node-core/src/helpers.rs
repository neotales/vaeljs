//! Shared cross-runtime helpers and embedded JS module factory for `node:*` wiring.

use std::fs;
use std::io;
use std::path::PathBuf;

use vaeljs_builtins::web_intrinsics::{STREAM_WEB_JS, WEB_GLOBALS_JS};
use vaeljs_std::crypto::envelope::random_bytes;
use vaeljs_std::fs::{FdTable, FsError, FsErrorCode};

use crate::error::{NodeCoreError, NodeCoreErrorCode, map_io_error};

// Unlike concat!, this accepts source constants from another crate. Keep the
// public factory sources as &'static str without joining at runtime.
macro_rules! concat_sources {
    ($($part:expr),+ $(,)?) => {{
        const LEN: usize = 0 $(+ ($part).len())+;
        const SOURCE: [u8; LEN] = {
            let parts = [$($part),+];
            let mut source = [0; LEN];
            let mut offset = 0;
            let mut part = 0;
            while part < parts.len() {
                let bytes = parts[part].as_bytes();
                let (_, tail) = source.split_at_mut(offset);
                let (target, _) = tail.split_at_mut(bytes.len());
                target.copy_from_slice(bytes);
                offset += bytes.len();
                part += 1;
            }
            source
        };
        match std::str::from_utf8(&SOURCE) {
            Ok(source) => source,
            Err(_) => panic!("concatenating strings preserves UTF-8"),
        }
    }};
}

macro_rules! build_node_compat_factory {
    ($v8_net_section:expr) => {
        concat_sources!(
            "(host, web) => {\n",
            include_str!("node_compat.js"),
            "\n",
            include_str!("js/fs_constants.js"),
            "\n",
            include_str!("js/fs.js"),
            "\n",
            include_str!("js/child_process_sync.js"),
            "\n",
            include_str!("js/events.js"),
            "\n",
            include_str!("js/channels.js"),
            "\n",
            include_str!("js/worker_threads.js"),
            "\n",
            include_str!("js/querystring.js"),
            "\n",
            include_str!("js/url.js"),
            "\n",
            include_str!("js/string_decoder.js"),
            "\n",
            include_str!("js/punycode.js"),
            "\n",
            include_str!("js/stream.js"),
            "\n",
            include_str!("js/child_process.js"),
            "\n",
            STREAM_WEB_JS,
            "\n",
            include_str!("js/timers.js"),
            "\n",
            include_str!("js/util.js"),
            "\n",
            include_str!("js/sea.js"),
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
            include_str!("js/v8_clone.js"),
            "\n",
            include_str!("js/v8.js"),
            "\n",
            include_str!("js/vm.js"),
            "\n",
            include_str!("js/test_reporters.js"),
            "\n",
            "const nodeTestNewController = () => webFetchExports.newAbortController();\n",
            include_str!("js/test.js"),
            "\n",
            include_str!("js/sqlite.js"),
            "\n",
            include_str!("js/ffi.js"),
            "\n",
            include_str!("js/web_fetch.js"),
            "\n",
            include_str!("js/web_websocket.js"),
            "\n",
            "const dgramSubscribeAbort = webFetchExports.subscribeSocketAbort;\n",
            "const dgramEmit = fnCallBind(EventEmitter.prototype.emit);\n",
            "const dgramOn = fnCallBind(EventEmitter.prototype.on);\n",
            "const dgramOnce = addTrackedOnce;\n",
            "const dgramRemove = fnCallBind(EventEmitter.prototype.removeListener);\n",
            include_str!("js/dgram.js"),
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
        "node:sys": utilMod,
        "node:util/types": utilTypesMod,
        "node:assert": assertCallable,
        "node:assert/strict": assertStrictCallable,
        "node:stream": streamMod,
        "node:stream/promises": streamPromisesMod,
        "node:stream/web": streamWebMod,
        "node:stream/consumers": streamConsumersMod,
        "node:string_decoder": stringDecoderMod,
        "node:punycode": punycodeMod,
        "node:querystring": querystringMod,
        "node:zlib": zlibMod,
        "node:diagnostics_channel": diagnosticsChannelMod,
        "node:perf_hooks": perfHooksMod,
        "node:tty": ttyMod,
        "node:module": moduleMod,
        "node:console": consoleMod,
        "node:constants": constantsMod,
        "node:v8": v8Mod,
        "node:test": nodeTestMod,
        "node:test/reporters": testReportersMod,
        "node:worker_threads": workerThreadsMod,
        "node:sea": seaMod,
    };
    if (sqliteMod !== undefined) result["node:sqlite"] = sqliteMod;
    if (ffiMod !== null) result["node:ffi"] = ffiMod;
    if (vmMod !== undefined) result["node:vm"] = vmMod;
    if (dgramMod !== undefined) result["node:dgram"] = dgramMod;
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
    if (typeof host.netTcpConnect === "function") {
        result["node:net"] = netMod;
        result["node:tls"] = tlsMod;
        result["node:http"] = httpMod;
        result["node:https"] = httpsMod;
        if (host.hasHttp2Surface === true || typeof host.http2Connect === "function") {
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
    const hasOwnIntrinsic = Object.hasOwn;
    const startsWithIntrinsic = String.prototype.startsWith;
    // Hoisted factory-scope declaration (matching the core factory): the
    // WebSocket installer captures this exact binding at factory boot, so
    // a later guest overwrite of the mutable `process.getBuiltinModule`
    // can never substitute the internal `node:net`/`node:tls` lookup.
    function getBuiltinModuleFn(specifier) {
        if (typeof specifier !== "string") return undefined;
        const prefixed = reflectApplyIntrinsic(startsWithIntrinsic, specifier, ["node:"]);
        if (!prefixed && nodeBuiltinNeedsPrefix(specifier)) return undefined;
        const key = prefixed ? specifier : "node:" + specifier;
        if (!reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [result, key])) return undefined;
        if (isBlockedNodeBuiltin(key)) return undefined;
        if (isBuiltinBlocked(key)) return undefined;
        if (key === "node:sys" && isBlockedNodeBuiltin("node:util")) return undefined;
        if (key === "node:sys") warnNodeSysDeprecated();
        return result[key];
    }
    processMod.getBuiltinModule = getBuiltinModuleFn;
    {
        const webGlobalsBag = Object.freeze({
            File: webFetchExports.File,
            FormData: webFetchExports.FormData,
            Headers: webFetchExports.Headers,
            Request: webFetchExports.Request,
            Response: webFetchExports.Response,
            fetch: webFetchExports.fetch,
            bindAbort: webFetchExports.bindAbort,
            bindWebSocket: webSocketExports.bindWebSocket,
            eventTargetListenersHolder: vaelEventTargetListenersHolder,
            messageEventHolder: vaelMessageEventHolder,
            isMessagePortBrand: _channels.isMessagePortBrand,
            inspectWebResponseBody: webFetchExports.inspectWebResponseBody,
            bindDOMException: (ctor) => {
                bindNodeDomException(ctor);
                const cryptoBind = webCrypto?.bindWebDomException;
                if (typeof cryptoBind === "function") cryptoBind(ctor);
            },
            bindStructuredClone: (fn) => bindNodeStructuredClone(fn),
            navigatorUserAgent: typeof host.navigatorUserAgent === "string" ? host.navigatorUserAgent : undefined,
            navigatorHardwareConcurrency: typeof host.osAvailableParallelism === "function" ? host.osAvailableParallelism() : undefined,
            nodeProcess: processMod,
            getBlobState,
            getFileState,
            createBlobFromPrivateBytes,
            createFileFromPrivateBytes,
            MessageChannel: _channels.MessageChannel,
            MessagePort: _channels.MessagePort,
            BroadcastChannel: _channels.BroadcastChannel,
        });
        Object.defineProperty(result, "__vaelSetBlockedBuiltins", {
            value: setBlockedBuiltins,
            enumerable: false,
            configurable: true,
            writable: false,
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
/// objects from engine-supplied host primitives (`host`) and the private
/// realm-local Web platform installer result (`web`).
///
/// Evaluated once per runtime context in both `vaeljs-core` (V8) and
/// `vaeljs-lite-core` (QuickJS) when `node-compat` is enabled. Supplies the
/// extended crypto adapters to `web`, but does not install Node globals.
///
/// # Tier 2 Host Callbacks
///
/// In addition to the Tier 1 `host.*` callbacks, runtimes wire the following
/// callbacks for the 14 Tier 2 `node:*` modules:
///
/// ## Shared (V8 & Lite)
/// - `host.ttyIsatty(fd: number) -> boolean`: Delegates to [`crate::tty::isatty`].
/// - `host.utilIsProxy(value) -> boolean`: Side-effect-free proxy brand check.
/// - `host.utilIsPromise(value) -> boolean`: Side-effect-free Promise brand check.
///   Rejects `Object.create(Promise.prototype)` and never reads `.then`.
/// - `host.utilIsMapIterator(value) -> boolean`: Native Map iterator brand check.
/// - `host.utilIsSetIterator(value) -> boolean`: Native Set iterator brand check.
/// - `host.utilIsModuleNamespaceObject(value) -> boolean`: Native module-namespace
///   brand check. Null-proto `toStringTag` lookalikes are rejected.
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
/// ## HTTP/2 (`node:http2`, optional `node-http2` backend, V8 and native Lite)
/// The same host contract is implemented by V8 (`h2 0.4.21`) and native Lite
/// (`simoom-h2 0.2.0` over `HostReactor` + `std::net` + `rustls` ALPN).
/// - `host.http2Connect(authority: string, options: object) -> Promise<{ id, authority, scheme, encrypted, alpnProtocol?, protocol?, remoteAddress?, remotePort?, localAddress?, localPort? }>`: Opens h2c or TLS, requires the peer to negotiate `h2`, and normalizes PEM buffers before the native call.
/// - `host.http2SessionNext(sessionId: number) -> Promise<object | null>`: Yields `goaway`, `error`, `close`, or `stream` session events; `null` ends the pump.
/// - `host.http2SessionPing(sessionId: number, payload: Uint8Array) -> Promise<number>`: Sends an 8-byte PING and resolves the round-trip milliseconds. Lite round-trips arbitrary payloads; V8/h2 carries only zero payloads (non-zero is rejected at the JS boundary).
/// - `host.http2SessionGoaway(sessionId: number, code: number, opaqueData?: Uint8Array) -> Promise<void>`: Lite sends a client GOAWAY with optional debug data; V8/h2 cannot send a client GOAWAY and reports `ERR_NOT_IMPLEMENTED`.
/// - `host.http2SessionClose(sessionId: number) -> Promise<void>` / `host.http2SessionDestroy(sessionId: number) -> Promise<void>`: Gracefully drain or immediately tear down a session.
/// - `host.http2Request(sessionId: number, headers: [string, string][], sensitive: string[], endStream: boolean) -> Promise<number>`: Sends validated request headers and resolves the HTTP/2 stream id.
/// - `host.http2StreamNext(sessionId: number, streamId: number) -> Promise<object>`: Yields `headers`, `response`, `data`, `trailers`, `end`, `reset`, or `error`; a discarded stream rejects with `ERR_HTTP2_STREAM_CANCEL` instead of looking like clean EOF.
/// - `host.http2ServerStreamTerminal(sessionId: number, streamId: number) -> Promise<object | null>`: Observes a server stream reset/error independently of queued DATA, or `null` when both native drivers finish normally.
/// - `host.http2StreamWrite(sessionId: number, streamId: number, data: Uint8Array) -> Promise<number>` / `host.http2StreamEnd` / `host.http2StreamClose(sessionId, streamId, code)`: Bounded request-body and RST_STREAM controls. Write budget is reserved before the native copy.
/// - `host.http2StreamConsume(sessionId: number, streamId: number, bytes: number) -> Promise<void>`: Releases HTTP/2 receive credit only after JS consumes data.
/// - `host.http2StreamRelease(sessionId: number, streamId: number) -> Promise<void>`: Drops consume/finished bookkeeping for a terminal stream.
/// - `host.http2ServerInformational(sessionId: number, streamId: number, status: number, headers: [string, string][]) -> Promise<void>`: Sends a 1xx informational response (100/102/103, never 101).
/// - `host.http2ServerListen(host: string, port: number, settings: object, tls: object | null, allowHTTP1: boolean) -> Promise<object>` / `http2ServerNext` / `http2ServerClose` / `http2ServerGoaway` / `http2ServerWindow` / `http2ServerRespond` / `http2ServerTrailers`: Server lifecycle, compatibility responses, trailers, and bounded settings. `allowHTTP1` hands negotiated HTTP/1.1 TLS sockets back to `node:http`.
#[allow(long_running_const_eval)]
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

/// Shared eager factory. The Lite runtime itself loads groups on demand.
///
/// NCONST-15: neither shipped runtime evaluates this eager factory (or
/// its eager `node:constants` construction); both `vaeljs-core` and
/// `vaeljs-lite-core` evaluate [`NODE_COMPAT_CORE_FACTORY_SOURCE`], where
/// `node:constants`/`node:fs` are lazy groups built on first access.
/// This eager source is retained for embedders and tests only.
pub const NODE_COMPAT_LITE_FACTORY_SOURCE: &str = NODE_COMPAT_FACTORY_SOURCE;

macro_rules! lazy_group_factory {
    ($bindings:expr, $body:expr, $return_expr:expr) => {
        concat!(
            "(deps) => {\n    \"use strict\";\n",
            r#"    const {
        host, isV8, hasTimers, hasFsPromises, hasAsyncZlib, hasAsyncCrypto, hasAsyncChildProcess,
        isBuiltinBlocked,
        isBlockedNodeBuiltin,
        MAX_CHILD_ARGS, MAX_CHILD_ENV, MAX_MAX_BUFFER, MAX_TO_BYTES, MAX_BLOB_BYTES, BUFFER_CONSTANTS,
        Blob, Buffer, EventEmitter, File, ReadableStream, Request, URL, WritableStream,
        abByteLengthOf, addAbortListener, arrayBufferProto, arrayIsArray, assertString,
        bindAsyncContinuation, createBlobFromPrivateBytes, cryptoMod, defineDataProp,
        dvBufferOf, dvByteLengthOf, dvByteOffsetOf, fileURLToPath, fnCallBind, bootFnBind,
        formatArgTypeReceived, formatWithOptions, getOwnPropertyDescriptor, getPrototypeOf,
        hasOwn, inspectFn, installLegacyCallable, isDeepLooseEqual, isDeepStrictEqual, innerDeepEqual,
        isRealArrayBuffer, isSharedArrayBuffer, makeArrayBuffer, _isBuiltinBlocked,
        makeError, makeNodeError, makeRangeError, makeTypeError, makeUint8Array, makeWeakMap, makeMap, makeSet,
        mathTrunc, mathMin, mathMax, mathFloor, symbolIterator, normalizeEncoding, numberIsFinite, numberIsInteger, objectCreate, computeTtyColorDepth, ttyHasColors,
        objectDefineProperty, objectFreeze, objectFromEntries, objectKeys, objectSetPrototypeOf, osMeta, osMod, osSignals, ownOpt, inheritedOpt, pathMod,
        processMod, promiseThen, bootPromiseThen, bootArraySort, bootArraySlice, numberToString, setForEach, reflectApplyIntrinsic, readViewSlice, sabByteLengthOf,
        scheduleMicrotask, scheduleNextTick, applyTtyWriteStreamSurface, ttyWriteCursorTo, ttyWriteMoveCursor,
        ttyWriteClearLine, ttyWriteClearScreenDown, bootBufferFrom,
        setAdd, setHas, snapshotProcessEnv, socketReadableEof,
        stringCoerce, stringFromCharCode, taBufferOf, taByteLengthOf, taByteOffsetOf, taTagOf,
        stringIndexOf, stringSlice, stringStartsWith, stringEndsWith, stringTrim, stringToUpperCase, stringLastIndexOf, stringMatch,
        stringToLowerCase, stringReplace, stringReplaceAll, bootStringCharCodeAt, bootStringValueOf,
        bootDecodeURIComponent, bootEncodeURIComponent, bootURIError, bootBufferToString, reflectOwnKeys,
        NativeWeakRef, weakRefDeref, NativeFinalizationRegistry,
        finalizationRegister, finalizationUnregister,
        timersMod, toBuffer, toBytes, toZlibBytes, typedArrayProto, typedArraySet, typedArraySubarray, typedArrayFill, uint8ViewSlice,
        typedArrayIndexOf, typedArrayLastIndexOf, stringFromCodePoint, nonSharedView, getBlobBytes,
        validateNonNegInt, weakMapGet, weakMapSet,
        bootPromiseResolve, bootPromiseReject, bootArrayFrom, bootArrayBufferIsView, bootQueueMicrotask, bootSetHas, reflectConstruct,
        bootNumberIsNaN, bootNumberIsSafeInteger, bootNumberParseInt,
        bootErrorCaptureStackTrace, bootProtos, bootErrorStackInfo, __vaelBootEeProtos, vmSimpleIdentifier,
        _runBuiltinSync, _bootBufferIsBuffer, _getBuiltin,
        bootstrapConsole,
        bootstrapConsoleMethods,
        bootUrlHrefGet, bootUrlProtocolGet,
        Object, Math, JSON, Reflect, Symbol,
        WeakMap, WeakSet, Map, Set, Promise, Array, Number, String, Boolean, Date, RegExp,
        Error, TypeError, RangeError, ArrayBuffer, Uint8Array, DataView, SharedArrayBuffer,
        BigInt, TextDecoder, textDecoderDecode, queueMicrotask
    } = deps;
    const isBuiltinBlockedFn = typeof _isBuiltinBlocked === "function" ? _isBuiltinBlocked : null;
"#,
            $bindings,
            "\n",
            $body,
            "\n    return ",
            $return_expr,
            ";\n}"
        )
    };
}

/// Core-only lazy-loading factory constructing bootstrap Web/Core `node:*`
/// modules and capturing all JS intrinsics eagerly before any user code runs.
///
/// Non-core modules (`fs`, `child_process`, `stream`, `http`, `http2`, `net`,
/// `tls`, `dns`, `zlib`, `readline`, `worker_threads`, etc.) are constructed on
/// first access through the host-supplied `loadGroup(group)` callback.
#[allow(long_running_const_eval)]
pub const NODE_COMPAT_CORE_FACTORY_SOURCE: &str = concat_sources!(
    "(host, loadGroup, web) => {\n",
    include_str!("node_compat.js"),
    "\n",
    r#"
    let cachedQsParse = null;
    let cachedQsStringify = null;
    function qsParse(str, sep, eq, options) {
        if (cachedQsParse === null) {
            const qsMod = getBuiltinModuleFn("node:querystring");
            if (!qsMod || typeof qsMod.parse !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_UNKNOWN_BUILTIN_MODULE",
                    "No such built-in module: node:querystring",
                );
            }
            cachedQsParse = qsMod.parse;
        }
        return cachedQsParse(str, sep, eq, options);
    }
    function qsStringify(obj, sep, eq, options) {
        if (cachedQsStringify === null) {
            const qsMod = getBuiltinModuleFn("node:querystring");
            if (!qsMod || typeof qsMod.stringify !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_UNKNOWN_BUILTIN_MODULE",
                    "No such built-in module: node:querystring",
                );
            }
            cachedQsStringify = qsMod.stringify;
        }
        return cachedQsStringify(obj, sep, eq, options);
    }
"#,
    include_str!("js/events.js"),
    "\n",
    include_str!("js/url.js"),
    "\n",
    include_str!("js/util.js"),
    "\n",
    include_str!("js/timers.js"),
    "\n",
    STREAM_WEB_JS,
    "\n",
    include_str!("js/perf_hooks.js"),
    "\n",
    include_str!("js/async_hooks.js"),
    "\n",
    include_str!("js/web_fetch.js"),
    "\n",
    include_str!("js/web_websocket.js"),
    "\n",
    include_str!("js/channels.js"),
    "\n",
    r#"
    const hasOwnIntrinsic = Object.hasOwn;
    const startsWithIntrinsic = String.prototype.startsWith;

    const __vaelBootEeProtos = objectFreeze({
        emit: fnCallBind(EventEmitter.prototype.emit),
        on: fnCallBind(EventEmitter.prototype.on),
        trackedOnce: addTrackedOnce,
        removeListener: fnCallBind(EventEmitter.prototype.removeListener),
        listenerCount: fnCallBind(EventEmitter.prototype.listenerCount),
    });

    function setBlockedBuiltins(specifiers) {
        if (!arrayIsArray(specifiers)) return;
        for (let index = 0; index < specifiers.length; index++) {
            const specifier = ownOpt(specifiers, index);
            if (typeof specifier === "string") {
                const normalized = normalizeBlockedBuiltin(specifier);
                if (normalized.length > 0) bootSetAdd(blockedBuiltinSet, normalized);
            }
        }
    }

    const coreModules = objectCreate(null);
    coreModules["node:path"] = pathMod;
    coreModules["node:path/posix"] = pathPosix;
    coreModules["node:path/win32"] = pathWin32;
    coreModules["node:os"] = osMod;
    coreModules["node:process"] = processMod;
    coreModules["node:buffer"] = bufferMod;
    coreModules["node:url"] = urlMod;
    coreModules["node:crypto"] = cryptoMod;
    coreModules["node:events"] = eventsMod;
    coreModules["node:util"] = utilMod;
    coreModules["node:sys"] = utilMod;
    coreModules["node:util/types"] = utilTypesMod;
    coreModules["node:stream/web"] = streamWebMod;
    coreModules["node:perf_hooks"] = perfHooksMod;
    coreModules["node:async_hooks"] = asyncHooksMod;
    if (hasTimers) {
        coreModules["node:timers"] = timersMod;
        coreModules["node:timers/promises"] = timersPromisesMod;
    }

    const lazySpecToGroup = objectCreate(null);
    lazySpecToGroup["node:fs"] = "fs";
    if (hasFsPromises) {
        lazySpecToGroup["node:fs/promises"] = "fs";
    }
    lazySpecToGroup["node:child_process"] = "child_process";
    lazySpecToGroup["node:stream"] = "stream";
    lazySpecToGroup["node:stream/promises"] = "stream";
    lazySpecToGroup["node:stream/consumers"] = "stream";
    lazySpecToGroup["node:string_decoder"] = "string_decoder";
    lazySpecToGroup["node:assert"] = "assert";
    lazySpecToGroup["node:assert/strict"] = "assert";
    lazySpecToGroup["node:console"] = "console";
    lazySpecToGroup["node:diagnostics_channel"] = "diagnostics_channel";
    lazySpecToGroup["node:querystring"] = "querystring";
    lazySpecToGroup["node:constants"] = "constants";
    lazySpecToGroup["node:module"] = "module";
    lazySpecToGroup["node:v8"] = "v8";
    if (typeof host.vmCheck === "function") lazySpecToGroup["node:vm"] = "vm";
    lazySpecToGroup["node:punycode"] = "punycode";
    lazySpecToGroup["node:test"] = "test";
    lazySpecToGroup["node:test/reporters"] = "test_reporters";
    lazySpecToGroup["node:sea"] = "sea";
    if (typeof host.vmCheck === "function") lazySpecToGroup["node:repl"] = "repl";
    // NQUIC-14: gate the `node:quic` group on the same predicate the host
    // reports (`hasQuic`), not on the mere presence of the host binding.
    // On Lite with host workers denied, `hasQuic` is false and the module
    // must be unresolvable, matching `process.features.quic === false`.
    if (host.hasQuic === true) lazySpecToGroup["node:quic"] = "quic";
    if (typeof host.sqlite === "function") lazySpecToGroup["node:sqlite"] = "sqlite";
    if (typeof host.ffiOpen === "function" && !isBlockedBuiltin("node:ffi")) {
        lazySpecToGroup["node:ffi"] = "ffi";
    }
    lazySpecToGroup["node:readline"] = "readline";
    lazySpecToGroup["node:readline/promises"] = "readline";
    lazySpecToGroup["node:zlib"] = "zlib";
    lazySpecToGroup["node:tty"] = "tty";
    lazySpecToGroup["node:worker_threads"] = "worker_threads";
    if (typeof host.dgramCreate === "function") lazySpecToGroup["node:dgram"] = "dgram";
    if (typeof host.netTcpConnect === "function") {
        lazySpecToGroup["node:net"] = "net";
        lazySpecToGroup["node:tls"] = "tls";
        lazySpecToGroup["node:http"] = "http";
        lazySpecToGroup["node:https"] = "http";
        lazySpecToGroup["node:dns"] = "dns";
        lazySpecToGroup["node:dns/promises"] = "dns";
        if (host.hasHttp2Surface === true || typeof host.http2Connect === "function") {
            lazySpecToGroup["node:http2"] = "http2";
        }
    }

    const loadedGroups = objectCreate(null);
    const loadedInternals = objectCreate(null);
    const loadedModules = objectCreate(null);
    let createRequireHook = null;
    let workerHostInitHook = null;

    const NativeSymbolCtor = Symbol;
    const bootObjectFacade = objectFreeze({
        __proto__: null,
        create: objectCreate,
        defineProperty: objectDefineProperty,
        freeze: objectFreeze,
        getOwnPropertyDescriptor,
        getOwnPropertySymbols: Object.getOwnPropertySymbols,
        hasOwn: Object.hasOwn,
        is: Object.is,
        keys: objectKeys,
        prototype: Object.prototype,
        setPrototypeOf: Object.setPrototypeOf,
    });
    const bootMathFacade = objectFreeze({
        __proto__: null,
        ceil: Math.ceil,
        floor: Math.floor,
        max: Math.max,
        min: Math.min,
    });
    const bootJsonFacade = objectFreeze({
        __proto__: null,
        parse: JSON.parse,
        stringify: JSON.stringify,
    });
    const bootReflectFacade = objectFreeze({
        __proto__: null,
        apply: Reflect.apply,
        construct: Reflect.construct,
    });
    const bootSymbolFacade = objectAssignSymbol();
    // `bootUrlHrefGet`/`bootUrlProtocolGet` are first defined in
    // `node_compat.js` (included above) so the eager factory shares
    // the same boot captures (SEC-L7). Re-capture them here, after
    // `url.js` has run, because the URL implementation installed by
    // then is the one that brands loader-created URLs (e.g.
    // `npm:` asset URLs); the early capture alone would reject
    // those. Reassignment (not redeclaration) keeps a single
    // binding handed to lazy groups through `coreDeps` below.
    try {
        const desc = getOwnPropertyDescriptor(URL.prototype, "href");
        if (desc && typeof desc.get === "function") bootUrlHrefGet = fnCallBind(desc.get);
    } catch {}
    try {
        const desc = getOwnPropertyDescriptor(URL.prototype, "protocol");
        if (desc && typeof desc.get === "function") bootUrlProtocolGet = fnCallBind(desc.get);
    } catch {}
    function objectAssignSymbol() {
        const sym = (...args) => reflectApplyIntrinsic(NativeSymbolCtor, undefined, args);
        sym.asyncDispose = NativeSymbolCtor.asyncDispose;
        sym.asyncIterator = NativeSymbolCtor.asyncIterator;
        sym.dispose = NativeSymbolCtor.dispose;
        sym.for = NativeSymbolCtor.for.bind(NativeSymbolCtor);
        sym.iterator = NativeSymbolCtor.iterator;
        sym.toStringTag = NativeSymbolCtor.toStringTag;
        return objectFreeze(sym);
    }

    // Captured once from the frozen host, before any user script can replace
    // the installed console. Lazy `node:console` must not read the mutable
    // global on first import. Own method values are snapshotted here so a
    // later overwrite cannot be mistaken for the trusted logging methods.
    const bootstrapConsole = host && host.bootstrapConsole;
    const bootstrapConsoleMethods = objectCreate(null);
    if (
        bootstrapConsole !== null
        && bootstrapConsole !== undefined
        && (typeof bootstrapConsole === "object" || typeof bootstrapConsole === "function")
    ) {
        const vaelConsoleMethodNames = ["log", "info", "warn", "error", "debug"];
        for (let i = 0; i < vaelConsoleMethodNames.length; i++) {
            const name = vaelConsoleMethodNames[i];
            let desc;
            try {
                desc = getOwnPropertyDescriptor(bootstrapConsole, name);
            } catch {
                continue;
            }
            if (!desc || !hasOwn(desc, "value") || typeof desc.value !== "function") continue;
            const methodDesc = objectCreate(null);
            methodDesc.value = desc.value;
            methodDesc.writable = false;
            methodDesc.enumerable = true;
            methodDesc.configurable = false;
            objectDefineProperty(bootstrapConsoleMethods, name, methodDesc);
        }
    }
    objectFreeze(bootstrapConsoleMethods);
    // Builtin ESM/CJS sync registry (NMOD-05): V8 facades register sync
    // closures into this array via the internal registry module (which
    // reaches it through `__vaelBuiltinSyncers` on the bootstrap root);
    // Lite instead supplies `host._runBuiltinSync`. `module.syncBuiltin
    // ESMExports` runs whichever mechanism the engine wired.
    const builtinSyncers = [];
    const runBuiltinSync = host !== null
        && host !== undefined
        && typeof host._runBuiltinSync === "function"
        ? () => host._runBuiltinSync()
        : () => {
              // M1: bounded indexed loop over the live array (length
              // captured first) -- zero `.slice()` / species dispatch.
              const count = builtinSyncers.length;
              for (let i = 0; i < count; i++) {
                  builtinSyncers[i]();
              }
          };
    const coreDeps = objectFreeze({
        __proto__: null,
        bootstrapConsole,
        bootstrapConsoleMethods,
        host, isV8, hasTimers, hasFsPromises, hasAsyncZlib, hasAsyncCrypto, hasAsyncChildProcess,
        isBuiltinBlocked,
        isBlockedNodeBuiltin,
        MAX_CHILD_ARGS, MAX_CHILD_ENV, MAX_MAX_BUFFER, MAX_TO_BYTES, MAX_BLOB_BYTES, BUFFER_CONSTANTS,
        Blob, Buffer, EventEmitter,
        File: webFetchExports.File,
        ReadableStream,
        Request: webFetchExports.Request,
        URL, WritableStream,
        TextDecoder: web.encoding.TextDecoder,
        // R3 (Sec M1): capture `decode` at boot, before any guest code can
        // replace `TextDecoder.prototype.decode`; lazy `node:sea` must use
        // this capture rather than binding whatever is installed when the
        // group first loads.
        textDecoderDecode: web.encoding && web.encoding.TextDecoder && web.encoding.TextDecoder.prototype && typeof web.encoding.TextDecoder.prototype.decode === "function" ? fnCallBind(web.encoding.TextDecoder.prototype.decode) : undefined,
        abByteLengthOf, addAbortListener, arrayBufferProto, arrayIsArray, assertString,
        bindAsyncContinuation, createBlobFromPrivateBytes, cryptoMod, defineDataProp,
        dvBufferOf, dvByteLengthOf, dvByteOffsetOf, fileURLToPath, fnCallBind, bootFnBind,
        formatArgTypeReceived, formatWithOptions, getOwnPropertyDescriptor, getPrototypeOf,
        hasOwn, inspectFn, installLegacyCallable, isDeepLooseEqual, isDeepStrictEqual, innerDeepEqual,
        isRealArrayBuffer, isSharedArrayBuffer, makeArrayBuffer, _isBuiltinBlocked: isBuiltinBlocked,
        makeError, makeNodeError, makeRangeError, makeTypeError, makeUint8Array, makeWeakMap, makeMap, makeSet,
        mathTrunc, mathMin, mathMax, mathFloor, symbolIterator, normalizeEncoding, numberIsFinite, numberIsInteger, objectCreate, computeTtyColorDepth, ttyHasColors,
        objectDefineProperty, objectFreeze, objectFromEntries, objectKeys, objectSetPrototypeOf, osMeta, osMod, osSignals, ownOpt, inheritedOpt, pathMod,
        processMod, nativeDlopen, promiseThen, bootPromiseThen, bootArraySort, bootArraySlice, numberToString, setForEach: bootSetForEach, reflectApplyIntrinsic, readViewSlice, sabByteLengthOf,
        scheduleMicrotask, scheduleNextTick, applyTtyWriteStreamSurface, ttyWriteCursorTo, ttyWriteMoveCursor,
        ttyWriteClearLine, ttyWriteClearScreenDown, bootBufferFrom,
        setAdd, setHas, snapshotProcessEnv, socketReadableEof,
        stringCoerce, stringFromCharCode, taBufferOf, taByteLengthOf, taByteOffsetOf, taTagOf,
        stringIndexOf, stringSlice, stringStartsWith, stringEndsWith, stringTrim, stringToUpperCase, stringLastIndexOf, stringMatch,
        stringToLowerCase, stringReplace, stringReplaceAll, bootStringCharCodeAt, bootStringValueOf,
        bootDecodeURIComponent, bootEncodeURIComponent, bootURIError, bootBufferToString, reflectOwnKeys,
        NativeWeakRef, weakRefDeref, NativeFinalizationRegistry,
        finalizationRegister, finalizationUnregister,
        timersMod, toBuffer, toBytes, toZlibBytes, typedArrayProto, typedArraySet, typedArraySubarray, typedArrayFill, uint8ViewSlice,
        typedArrayIndexOf, typedArrayLastIndexOf, stringFromCodePoint, nonSharedView, getBlobBytes,
        validateNonNegInt, weakMapGet, weakMapSet,
        bootPromiseResolve, bootPromiseReject, bootArrayFrom, bootArrayBufferIsView, bootQueueMicrotask, bootSetHas, reflectConstruct,
        bootNumberIsNaN, bootNumberIsSafeInteger, bootNumberParseInt,
        bootErrorCaptureStackTrace, bootProtos, bootErrorStackInfo, __vaelBootEeProtos, vmSimpleIdentifier,
        _runBuiltinSync: runBuiltinSync,
        _bootBufferIsBuffer: Buffer.isBuffer,
        Object: bootObjectFacade,
        Math: bootMathFacade,
        JSON: bootJsonFacade,
        Reflect: bootReflectFacade,
        Symbol: bootSymbolFacade,
        bootUrlHrefGet,
        bootUrlProtocolGet,
        WeakMap: bootProtos.NativeWeakMap,
        WeakSet: bootProtos.NativeWeakSet,
        Map: bootProtos.NativeMap,
        Set: bootProtos.NativeSet,
        Promise: bootProtos.NativePromise,
        Array: bootProtos.NativeArray,
        Number: bootProtos.NativeNumber,
        String: bootProtos.NativeString,
        Boolean,
        Date: bootProtos.NativeDate,
        RegExp: bootProtos.NativeRegExp,
        Error: bootProtos.NativeError,
        TypeError: makeTypeError,
        RangeError: makeRangeError,
        ArrayBuffer: bootProtos.NativeArrayBuffer,
        Uint8Array: makeUint8Array,
        DataView: bootProtos.NativeDataView,
        SharedArrayBuffer: typeof SharedArrayBuffer === "function" ? SharedArrayBuffer : undefined,
        BigInt: bootProtos.NativeBigInt,
        queueMicrotask: bootQueueMicrotask,
        _channels,
        _isRealAbortSignal: (signal) => {
            try {
                return isRealAbortSignal(signal);
            } catch {
                return false;
            }
        },
        _getBuiltin: (spec) => getBuiltinModuleFn(spec),
        _newAbortController: webFetchExports.newAbortController,
        _dgramSubscribeAbort: webFetchExports.subscribeSocketAbort,
        _getInternal: (groupName) => {
            ensureGroup(groupName);
            return loadedInternals[groupName];
        },
        _applyModuleHook: (mod) => {
            if (typeof createRequireHook === "function") {
                defineDataProp(mod, "createRequire", createRequireHook);
            }
        },
        _applyWorkerHostInit: (mod) => {
            if (typeof workerHostInitHook === "function") {
                workerHostInitHook(mod);
            }
        },
    });

    function ensureGroup(groupName) {
        if (reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [loadedGroups, groupName])) {
            return loadedGroups[groupName];
        }
        const factory = loadGroup(groupName);
        if (typeof factory !== "function") {
            throw new makeError(`missing node built-in group: ${groupName}`);
        }
        const out = factory(coreDeps);
        if (out && out.modules) {
            const modKeys = objectKeys(out.modules);
            for (let i = 0; i < modKeys.length; i++) {
                const modKey = modKeys[i];
                loadedModules[modKey] = out.modules[modKey];
            }
        }
        if (out && out.internal !== undefined) {
            loadedInternals[groupName] = out.internal;
        }
        loadedGroups[groupName] = out;
        return out;
    }

    function getBuiltinModuleFn(specifier) {
        if (typeof specifier !== "string") return undefined;
        const prefixed = reflectApplyIntrinsic(startsWithIntrinsic, specifier, ["node:"]);
        if (!prefixed && nodeBuiltinNeedsPrefix(specifier)) return undefined;
        const key = prefixed ? specifier : "node:" + specifier;
        // `blocked_builtins` applies to this surface too, not just ESM import,
        // CJS require, and `Vael.getBuiltInModule`.
        if (isBlockedBuiltin(key)) return undefined;
        if (isBlockedNodeBuiltin(key)) return undefined;
        if (isBuiltinBlocked(key)) return undefined;
        if (key === "node:sys" && isBlockedNodeBuiltin("node:util")) return undefined;
        if (reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [coreModules, key])) {
            if (key === "node:sys") warnNodeSysDeprecated();
            return coreModules[key];
        }
        if (reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [loadedModules, key])) {
            if (key === "node:sys") warnNodeSysDeprecated();
            return loadedModules[key];
        }
        if (reflectApplyIntrinsic(hasOwnIntrinsic, undefined, [lazySpecToGroup, key])) {
            ensureGroup(lazySpecToGroup[key]);
            if (key === "node:sys") warnNodeSysDeprecated();
            return loadedModules[key];
        }
        return undefined;
    }

    processMod.getBuiltinModule = getBuiltinModuleFn;

    const result = {
        "node:path": pathMod,
        "node:path/posix": pathPosix,
        "node:path/win32": pathWin32,
        "node:os": osMod,
        "node:process": processMod,
        "node:buffer": bufferMod,
        "node:url": urlMod,
        "node:crypto": cryptoMod,
        "node:events": eventsMod,
        "node:util": utilMod,
        "node:sys": utilMod,
        "node:util/types": utilTypesMod,
        "node:stream/web": streamWebMod,
        "node:perf_hooks": perfHooksMod,
        "node:async_hooks": asyncHooksMod,
    };
    if (hasTimers) {
        result["node:timers"] = timersMod;
        result["node:timers/promises"] = timersPromisesMod;
    }
    const webGlobalsBag = Object.freeze({
        File: webFetchExports.File,
        FormData: webFetchExports.FormData,
        Headers: webFetchExports.Headers,
        Request: webFetchExports.Request,
        Response: webFetchExports.Response,
        fetch: webFetchExports.fetch,
        bindAbort: webFetchExports.bindAbort,
        bindWebSocket: webSocketExports.bindWebSocket,
            eventTargetListenersHolder: vaelEventTargetListenersHolder,
            messageEventHolder: vaelMessageEventHolder,
            isMessagePortBrand: _channels.isMessagePortBrand,
        inspectWebResponseBody: webFetchExports.inspectWebResponseBody,
        bindDOMException: (ctor) => {
            bindNodeDomException(ctor);
            const cryptoBind = webCrypto?.bindWebDomException;
            if (typeof cryptoBind === "function") cryptoBind(ctor);
        },
        bindStructuredClone: (fn) => bindNodeStructuredClone(fn),
        navigatorUserAgent: typeof host.navigatorUserAgent === "string" ? host.navigatorUserAgent : undefined,
        navigatorHardwareConcurrency: typeof host.osAvailableParallelism === "function" ? host.osAvailableParallelism() : undefined,
        nodeProcess: processMod,
        getBlobState,
        getFileState,
        createBlobFromPrivateBytes,
        createFileFromPrivateBytes,
        MessageChannel: _channels.MessageChannel,
        MessagePort: _channels.MessagePort,
        BroadcastChannel: _channels.BroadcastChannel,
    });
    objectDefineProperty(result, "__vaelWebGlobals", {
        value: webGlobalsBag,
        enumerable: false,
        configurable: true,
        writable: false,
    });
    objectDefineProperty(result, "__vaelGetBuiltin", {
        value: getBuiltinModuleFn,
        enumerable: false,
        configurable: true,
        writable: false,
    });
    objectDefineProperty(result, "__vaelSetBlockedBuiltins", {
        value: setBlockedBuiltins,
        enumerable: false,
        configurable: true,
        writable: false,
    });
    objectDefineProperty(result, "__vaelSetCreateRequire", {
        value: (fn) => {
            createRequireHook = fn;
            // The CJS runtime factory may have evaluated the
            // `node:module` group before this hook was wired (its
            // `Module._cache` install forces the lazy group); re-apply
            // to the already-loaded module so `Module.createRequire`
            // still becomes the confined loader.
            const loadedModule = loadedModules["node:module"];
            if (loadedModule !== undefined && loadedModule !== null) {
                defineDataProp(loadedModule, "createRequire", fn);
            }
        },
        enumerable: false,
        configurable: true,
        writable: false,
    });
    objectDefineProperty(result, "__vaelSetWorkerHostInit", {
        value: (fn) => { workerHostInitHook = fn; },
        enumerable: false,
        configurable: true,
        writable: false,
    });
    objectDefineProperty(result, "__vaelBuiltinSyncers", {
        value: builtinSyncers,
        enumerable: false,
        configurable: true,
        writable: false,
    });
    return result;
}
"#,
);

const LAZY_GROUP_STREAM_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/stream.js"),
    r#"{ modules: { "node:stream": streamMod, "node:stream/promises": streamPromisesMod, "node:stream/consumers": streamConsumersMod }, internal: { kReadableState, Readable, Writable, Duplex } }"#
);

const LAZY_GROUP_FS_SOURCE: &str = lazy_group_factory!(
    r#"    const __vaelGetStreamBindings = () => ({
        Readable: deps._getBuiltin("node:stream").Readable,
        Writable: deps._getBuiltin("node:stream").Writable,
        kReadableState: deps._getInternal("stream").kReadableState,
    });"#,
    concat!(
        include_str!("js/fs_constants.js"),
        "\n",
        include_str!("js/fs.js"),
    ),
    r#"(() => {
        const modules = { "node:fs": fsMod };
        if (hasFsPromises) modules["node:fs/promises"] = fsPromisesMod;
        return { modules, internal: { toFsPath } };
    })()"#
);

const LAZY_GROUP_CHILD_PROCESS_SOURCE: &str = lazy_group_factory!(
    r#"    const { toFsPath } = deps._getInternal("fs");
    const { Readable, Writable } = deps._getBuiltin("node:stream");"#,
    concat!(
        include_str!("js/child_process_sync.js"),
        "\n",
        include_str!("js/child_process.js"),
    ),
    r#"{ modules: { "node:child_process": childProcessMod } }"#
);

const LAZY_GROUP_STRING_DECODER_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/string_decoder.js"),
    r#"{ modules: { "node:string_decoder": stringDecoderMod } }"#
);

const LAZY_GROUP_ASSERT_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/assert.js"),
    r#"{ modules: { "node:assert": assertCallable, "node:assert/strict": assertStrictCallable } }"#
);

const LAZY_GROUP_CONSOLE_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/console.js"),
    r#"{ modules: { "node:console": nodeConsoleExport } }"#
);

const LAZY_GROUP_DIAGNOSTICS_CHANNEL_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/diagnostics_channel.js"),
    r#"{ modules: { "node:diagnostics_channel": diagnosticsChannelMod } }"#
);

const LAZY_GROUP_QUERYSTRING_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/querystring.js"),
    r#"{ modules: { "node:querystring": querystringMod } }"#
);

const LAZY_GROUP_CONSTANTS_SOURCE: &str = lazy_group_factory!(
    // NCONST-02/NCONST-04: constants are inert numbers. Do not force the
    // whole `node:fs` group (and do not couple availability to the fs
    // blocklist); `constants.js` builds the fs group from the shared
    // `vaelMakeFsConstants` table when `fsMod` is null.
    "    const fsMod = null;",
    concat!(
        include_str!("js/fs_constants.js"),
        "\n",
        include_str!("js/constants.js"),
    ),
    r#"{ modules: { "node:constants": constantsMod } }"#
);

const LAZY_GROUP_MODULE_SOURCE: &str = lazy_group_factory!(
    r#"    const nativeDlopen = deps.nativeDlopen;
    // Capture node:fs once (NMOD-17): repeated `findPackageJSON` calls
    // must not re-resolve the builtin through `_getBuiltin` per stat.
    const fsMod = (() => {
        let captured = null;
        const get = () => {
            if (captured === null) captured = deps._getBuiltin("node:fs");
            return captured;
        };
        return {
            existsSync: (...a) => get().existsSync(...a),
            statSync: (...a) => get().statSync(...a),
            mkdirSync: (...a) => get().mkdirSync(...a),
            rmSync: (...a) => get().rmSync(...a),
        };
    })();"#,
    concat!(
        include_str!("js/module.js"),
        "\n    deps._applyModuleHook(moduleMod);"
    ),
    r#"{ modules: { "node:module": moduleMod } }"#
);

const LAZY_GROUP_V8_SOURCE: &str = lazy_group_factory!(
    "",
    concat!(
        include_str!("js/v8_clone.js"),
        "\n",
        include_str!("js/v8.js")
    ),
    r#"{ modules: { "node:v8": v8Mod } }"#
);

const LAZY_GROUP_VM_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/vm.js"),
    r#"{ modules: { "node:vm": vmMod } }"#
);

const LAZY_GROUP_PUNYCODE_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/punycode.js"),
    r#"{ modules: { "node:punycode": punycodeMod } }"#
);

const LAZY_GROUP_TEST_REPORTERS_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/test_reporters.js"),
    r#"{ modules: { "node:test/reporters": testReportersMod } }"#
);

const LAZY_GROUP_TEST_SOURCE: &str = lazy_group_factory!(
    r#"const assertStrictCallable = deps._getBuiltin("node:assert/strict");
       const nodeTestNewController = deps._newAbortController;
       const nodeTestAsyncHooksMod = deps._getBuiltin("node:async_hooks");
       const testReportersMod = deps._getBuiltin("node:test/reporters");"#,
    include_str!("js/test.js"),
    r#"{ modules: { "node:test": nodeTestMod } }"#
);

const LAZY_GROUP_SQLITE_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/sqlite.js"),
    r#"{ modules: { "node:sqlite": sqliteMod } }"#
);

const LAZY_GROUP_FFI_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/ffi.js"),
    r#"{ modules: (() => { const m = {}; if (ffiMod !== null) m["node:ffi"] = ffiMod; return m; })() }"#
);

const LAZY_GROUP_SEA_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/sea.js"),
    r#"{ modules: { "node:sea": seaMod } }"#
);

const LAZY_GROUP_REPL_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/repl.js"),
    r#"{ modules: { "node:repl": replMod } }"#
);

const LAZY_GROUP_READLINE_SOURCE: &str = lazy_group_factory!(
    r#"    const { StringDecoder } = deps._getBuiltin("node:string_decoder");"#,
    include_str!("js/readline.js"),
    r#"{ modules: { "node:readline": readlineMod, "node:readline/promises": readlinePromisesMod } }"#
);

const LAZY_GROUP_ZLIB_SOURCE: &str = lazy_group_factory!(
    r#"    const { Transform } = deps._getBuiltin("node:stream");"#,
    include_str!("js/zlib.js"),
    r#"{ modules: { "node:zlib": zlibMod } }"#
);

const LAZY_GROUP_TTY_SOURCE: &str = lazy_group_factory!(
    r#"    const netModRaw = isV8 && typeof host.netTcpConnect === "function" ? deps._getBuiltin("node:net") : null;
    const netMod = netModRaw && typeof netModRaw.Socket === "function" ? netModRaw : null;
    const streamModForTty = deps._getBuiltin("node:stream");
    const streamInternalForTty = streamModForTty ? null : deps._getInternal("stream");
    const Writable = netMod === null
        ? ((streamModForTty && streamModForTty.Writable) || (streamInternalForTty && streamInternalForTty.Writable))
        : undefined;
    const Readable = (streamModForTty && streamModForTty.Readable)
        || (streamInternalForTty && streamInternalForTty.Readable)
        || Writable;"#,
    include_str!("js/tty.js"),
    r#"{ modules: { "node:tty": ttyMod } }"#
);

const LAZY_GROUP_WORKER_THREADS_SOURCE: &str = lazy_group_factory!(
    "    const _channels = deps._channels;",
    concat!(
        include_str!("js/worker_threads.js"),
        "\n    deps._applyWorkerHostInit(workerThreadsMod);"
    ),
    r#"{ modules: { "node:worker_threads": workerThreadsMod } }"#
);

const LAZY_GROUP_NET_SOURCE: &str = lazy_group_factory!(
    r#"    const { Duplex } = deps._getBuiltin("node:stream");"#,
    include_str!("js/net.js"),
    r#"{ modules: { "node:net": netMod }, internal: { getNetSocketId, setNetSocketId, getNetSocketToken, setNetSocketToken, getNetServerId, setNetServerId, allocNetConnectToken } }"#
);

const LAZY_GROUP_DGRAM_SOURCE: &str = lazy_group_factory!(
    r#"    const dgramSubscribeAbort = deps._dgramSubscribeAbort;
    const dgramEmit = __vaelBootEeProtos.emit;
    const dgramOn = __vaelBootEeProtos.on;
    const dgramOnce = __vaelBootEeProtos.trackedOnce;
    const dgramRemove = __vaelBootEeProtos.removeListener;"#,
    include_str!("js/dgram.js"),
    r#"{ modules: { "node:dgram": dgramMod } }"#
);

const LAZY_GROUP_TLS_SOURCE: &str = lazy_group_factory!(
    r#"    const netMod = deps._getBuiltin("node:net");
    const { getNetSocketId, setNetSocketId, allocNetConnectToken } = deps._getInternal("net");
    const { Duplex } = deps._getBuiltin("node:stream");"#,
    include_str!("js/tls.js"),
    r#"{ modules: { "node:tls": tlsMod }, internal: { tlsHttp1Only, isGenuineTlsSocket, makeTlsSocketFromId } }"#
);

const LAZY_GROUP_DNS_SOURCE: &str = lazy_group_factory!(
    r#"    const netMod = deps._getBuiltin("node:net");"#,
    include_str!("js/dns.js"),
    r#"{ modules: { "node:dns": dnsMod, "node:dns/promises": dnsPromisesMod } }"#
);

const LAZY_GROUP_HTTP_SOURCE: &str = lazy_group_factory!(
    r#"    const netMod = deps._getBuiltin("node:net");
    const tlsMod = deps._getBuiltin("node:tls");
    const { tlsHttp1Only, isGenuineTlsSocket } = deps._getInternal("tls");
    const { Readable, Writable } = deps._getBuiltin("node:stream");"#,
    concat!(
        include_str!("js/http.js"),
        "\n",
        include_str!("js/https.js"),
    ),
    r#"{ modules: { "node:http": httpMod, "node:https": httpsMod }, internal: { attachHttpConnection } }"#
);

const LAZY_GROUP_QUIC_SOURCE: &str = lazy_group_factory!(
    "",
    include_str!("js/quic.js"),
    r#"{ modules: { "node:quic": quicMod } }"#
);

const LAZY_GROUP_HTTP2_SOURCE: &str = lazy_group_factory!(
    r#"    const netMod = deps._getBuiltin("node:net");
    const tlsMod = deps._getBuiltin("node:tls");
    const { makeTlsSocketFromId } = deps._getInternal("tls");
    const fsMod = deps._getBuiltin("node:fs");
    const { Readable, Writable, Duplex } = deps._getBuiltin("node:stream");
    const { kReadableState } = deps._getInternal("stream");
    const attachHttpConnection = (server, socket) => deps._getInternal("http").attachHttpConnection(server, socket);
    const refOpPromise = host.refOpPromise;
    const unrefOpPromise = host.unrefOpPromise;"#,
    include_str!("js/http2.js"),
    r#"{ modules: (() => { const m = {}; if (http2Mod !== null) m["node:http2"] = http2Mod; return m; })() }"#
);

/// Returns the static factory source for a lazy `node:*` module group, or
/// `None` if `group` is unknown or disabled for the requested engine.
pub fn lazy_node_group_source(group: &str, is_v8: bool) -> Option<&'static str> {
    match group {
        "stream" => Some(LAZY_GROUP_STREAM_SOURCE),
        "fs" => Some(LAZY_GROUP_FS_SOURCE),
        "child_process" => Some(LAZY_GROUP_CHILD_PROCESS_SOURCE),
        "string_decoder" => Some(LAZY_GROUP_STRING_DECODER_SOURCE),
        "assert" => Some(LAZY_GROUP_ASSERT_SOURCE),
        "console" => Some(LAZY_GROUP_CONSOLE_SOURCE),
        "diagnostics_channel" => Some(LAZY_GROUP_DIAGNOSTICS_CHANNEL_SOURCE),
        "querystring" => Some(LAZY_GROUP_QUERYSTRING_SOURCE),
        "constants" => Some(LAZY_GROUP_CONSTANTS_SOURCE),
        "module" => Some(LAZY_GROUP_MODULE_SOURCE),
        "v8" => Some(LAZY_GROUP_V8_SOURCE),
        "vm" => Some(LAZY_GROUP_VM_SOURCE),
        "punycode" => Some(LAZY_GROUP_PUNYCODE_SOURCE),
        "test" => Some(LAZY_GROUP_TEST_SOURCE),
        "test_reporters" => Some(LAZY_GROUP_TEST_REPORTERS_SOURCE),
        "sea" => Some(LAZY_GROUP_SEA_SOURCE),
        "repl" if is_v8 || cfg!(not(target_arch = "wasm32")) => Some(LAZY_GROUP_REPL_SOURCE),
        "sqlite" => Some(LAZY_GROUP_SQLITE_SOURCE),
        "ffi" => Some(LAZY_GROUP_FFI_SOURCE),
        "readline" => Some(LAZY_GROUP_READLINE_SOURCE),
        "zlib" => Some(LAZY_GROUP_ZLIB_SOURCE),
        "tty" => Some(LAZY_GROUP_TTY_SOURCE),
        "worker_threads" => Some(LAZY_GROUP_WORKER_THREADS_SOURCE),
        "dgram" => Some(LAZY_GROUP_DGRAM_SOURCE),
        "net" => Some(LAZY_GROUP_NET_SOURCE),
        "tls" => Some(LAZY_GROUP_TLS_SOURCE),
        "dns" => Some(LAZY_GROUP_DNS_SOURCE),
        "http" => Some(LAZY_GROUP_HTTP_SOURCE),
        "http2" => Some(LAZY_GROUP_HTTP2_SOURCE),
        "quic" if is_v8 || cfg!(not(target_arch = "wasm32")) => Some(LAZY_GROUP_QUIC_SOURCE),
        _ => None,
    }
}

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
pub const WEB_GLOBALS_INSTALL_SOURCE: &str = WEB_GLOBALS_JS;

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

/// Default maximum file size read by `node:fs` `readFileSync` /
/// `promises.readFile`. Matches Node's `kMaxLength` bound (`2 GiB - 1`,
/// NFS-18) instead of the former 64 MiB cap.
pub const DEFAULT_MAX_FS_READ_BYTES: u64 = 2_147_483_647;

/// Aggregate staging budget for concurrent npm virtual-FS reads. Virtual
/// snapshots are fully materialized by the loader, so this aggregate
/// stays bounded independently of the native per-file read cap above.
pub const NPM_VIRTUAL_AGGREGATE_READ_BYTES: u64 = 64 * 1024 * 1024;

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

const MKSTEMP_ATTEMPTS: usize = 32;

/// Creates a unique temporary file whose path starts with `prefix` + 6
/// random ASCII characters, matching `fs.mkstempSync(prefix)` (SEC-L13).
///
/// Entropy comes from the OS CSPRNG and creation fails closed when it
/// is unavailable (never a time-based fallback). The file is created
/// with `O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW` and mode `0o600` on
/// Unix, then registered in `fd_table`; returns `(virtual_fd, path)`.
pub fn mkstemp(prefix: &str, fd_table: &FdTable) -> Result<(u32, PathBuf), NodeCoreError> {
    if prefix.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkstemp prefix must not be empty",
        });
    }
    if prefix.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkstemp prefix must not contain a NUL byte",
        });
    }

    for _ in 0..MKSTEMP_ATTEMPTS {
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
        let mut opts = fs::OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
            let nofollow = i32::try_from(vaeljs_std::fs::O_NOFOLLOW).unwrap_or(0);
            let cloexec = i32::try_from(vaeljs_std::fs::O_CLOEXEC).unwrap_or(0);
            opts.custom_flags(nofollow | cloexec);
        }
        match opts.open(&path) {
            Ok(file) => {
                // Registration failure (e.g. EMFILE) must not orphan the
                // freshly created file on disk.
                let fd = match fd_table.register_file_with_path(
                    file,
                    true,
                    true,
                    false,
                    Some(path.clone()),
                ) {
                    Ok(fd) => fd,
                    Err(err) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(NodeCoreError::Fs(err));
                    }
                };
                return Ok((fd, path));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io_error("create temporary file", err)),
        }
    }

    Err(NodeCoreError::Io {
        context: "create temporary file",
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate a unique temporary file",
        ),
    })
}

/// Checked-mode `mkdtemp`: creates the directory inside the pinned
/// no-follow parent of `prefix` (`mkdirat` retry loop), so a swapped
/// ancestor symlink cannot redirect creation outside the authorized
/// tree.
pub fn mkdtemp_checked(prefix: &str) -> Result<PathBuf, NodeCoreError> {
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
    vaeljs_std::fs::mkdtemp_prefix_checked_nofollow(std::path::Path::new(prefix))
        .map_err(NodeCoreError::Fs)
}

/// Checked-mode `mkstemp`: creates the file with
/// `O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW` inside the pinned
/// no-follow parent of `prefix`, then registers it in `fd_table`.
pub fn mkstemp_checked(prefix: &str, fd_table: &FdTable) -> Result<(u32, PathBuf), NodeCoreError> {
    if prefix.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkstemp prefix must not be empty",
        });
    }
    if prefix.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "mkstemp prefix must not contain a NUL byte",
        });
    }
    let (file, path) =
        vaeljs_std::fs::mkstemp_prefix_checked_nofollow(std::path::Path::new(prefix))
            .map_err(NodeCoreError::Fs)?;
    match fd_table.register_file_with_path(file, true, true, false, Some(path.clone())) {
        Ok(fd) => Ok((fd, path)),
        Err(err) => {
            let _ = std::fs::remove_file(&path);
            Err(NodeCoreError::Fs(err))
        }
    }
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
        FsErrorCode::BadResource => "EBADF",
        FsErrorCode::NotFound => "ENOENT",
        FsErrorCode::AlreadyExists => "EEXIST",
        FsErrorCode::PermissionDenied => "EACCES",
        FsErrorCode::PolicyDenied => "ERR_ACCESS_DENIED",
        FsErrorCode::IsADirectory => "EISDIR",
        FsErrorCode::NotADirectory => "ENOTDIR",
        FsErrorCode::DirectoryNotEmpty => "ENOTEMPTY",
        FsErrorCode::InvalidPath | FsErrorCode::InvalidArgument | FsErrorCode::InvalidUtf8 => {
            "EINVAL"
        }
        FsErrorCode::TooLarge => "ERR_FS_FILE_TOO_LARGE",
        FsErrorCode::CrossDevice => "EXDEV",
        FsErrorCode::StorageFull => "ENOSPC",
        FsErrorCode::FilesystemLoop => "ELOOP",
        FsErrorCode::NameTooLong => "ENAMETOOLONG",
        FsErrorCode::ResourceBusy => "EBUSY",
        FsErrorCode::ReadOnlyFilesystem => "EROFS",
        FsErrorCode::TooManyOpenFiles => "EMFILE",
        FsErrorCode::FileTooLarge => "EFBIG",
        FsErrorCode::QuotaExceeded => "EDQUOT",
        FsErrorCode::Unsupported => "ENOSYS",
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
            NodeCoreErrorCode::InvalidEncoding => "ERR_INVALID_ARG_VALUE",
            NodeCoreErrorCode::InvalidUrlScheme => "ERR_INVALID_URL_SCHEME",
            NodeCoreErrorCode::InvalidFileUrlHost => "ERR_INVALID_FILE_URL_HOST",
            NodeCoreErrorCode::InvalidFileUrlPath => "ERR_INVALID_FILE_URL_PATH",
            NodeCoreErrorCode::InvalidInput
            | NodeCoreErrorCode::InvalidPath
            | NodeCoreErrorCode::InvalidUtf8 => "EINVAL",
            NodeCoreErrorCode::InputTooLarge => "ERR_OUT_OF_RANGE",
            NodeCoreErrorCode::OutputTooLarge => "ERR_BUFFER_TOO_LARGE",
            NodeCoreErrorCode::ZlibDataError => "Z_DATA_ERROR",
            NodeCoreErrorCode::ZlibBufError => "Z_BUF_ERROR",
            NodeCoreErrorCode::ZlibNeedDict => "Z_NEED_DICT",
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
    fn mkstemp_creates_unique_file_and_validates_prefix() {
        let table = FdTable::new();
        assert_eq!(
            mkstemp("", &table).unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        assert_eq!(
            mkstemp("bad\0prefix", &table).unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        let base = tempfile::tempdir().unwrap();
        let prefix = base.path().join("node-tmp-");
        let (fd, created) = mkstemp(prefix.to_str().unwrap(), &table).unwrap();
        assert!(created.is_file());
        assert!(
            created
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("node-tmp-")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let meta = std::fs::metadata(&created).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }
        let mut buf = [0u8; 4];
        assert_eq!(table.read(fd, &mut buf, None).unwrap(), 0);
        table.write(fd, b"xy", None).unwrap();
        table.close(fd).unwrap();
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
        assert!(src.starts_with("(host, web) =>"));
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
                .contains("return function (__vael_e, __vael_r, __vael_m, __vael_f, __vael_d)")
        );
        assert!(NPM_CJS_RUNTIME_SOURCE.contains(
            "return function (exports = __vael_e, require = __vael_r, module = __vael_m, __filename = __vael_f, __dirname = __vael_d)"
        ));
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
            // `node:repl` is registered through the lazy group registry in
            // both runtimes; the eager factory cannot evaluate it because it
            // depends on `node:readline` and `node:vm` group loading.
            if *specifier == "node:repl" {
                assert!(NODE_COMPAT_CORE_FACTORY_SOURCE.contains("\"node:repl\""));
                continue;
            }
            // `node:punycode` is present in BOTH the eager factories and
            // the lazy core registry (single construction in each).
            if *specifier == "node:punycode" {
                assert!(NODE_COMPAT_CORE_FACTORY_SOURCE.contains("\"node:punycode\""));
                assert!(src.contains("\"node:punycode\": punycodeMod"));
                continue;
            }
            assert!(
                src.contains(&format!("\"{specifier}\"")),
                "factory source missing {specifier}"
            );
        }
        for specifier in crate::canonical::SUPPORTED_LITE_NODE_MODULES {
            if *specifier != "node:repl" {
                assert!(
                    src.contains(&format!("\"{specifier}\"")),
                    "factory source missing Lite specifier {specifier}"
                );
            }
            assert!(
                NODE_COMPAT_LITE_FACTORY_SOURCE.contains(&format!("\"{specifier}\""))
                    || *specifier == "node:repl",
                "lite factory source missing Lite specifier {specifier}"
            );
        }
        let lite_src = NODE_COMPAT_LITE_FACTORY_SOURCE.trim();
        assert!(lite_src.starts_with("(host, web) =>"));
        assert!(lite_src.ends_with('}'));
        assert!(!lite_src.contains("globalThis"));
    }

    #[test]
    fn eager_factories_include_node_punycode() {
        // Both public eager factories must construct `node:punycode`
        // (the lazy core factory keeps its on-demand group loading).
        for src in [NODE_COMPAT_FACTORY_SOURCE, NODE_COMPAT_LITE_FACTORY_SOURCE] {
            assert!(
                src.contains("\"node:punycode\": punycodeMod"),
                "eager factory missing node:punycode result entry"
            );
            assert!(
                src.contains("punycodeMod"),
                "eager factory missing punycode module construction"
            );
        }
        // Lazy runtime loading is preserved alongside the eager entry.
        assert!(NODE_COMPAT_CORE_FACTORY_SOURCE.contains("\"node:punycode\""));
        assert!(lazy_node_group_source("punycode", true).is_some());
        assert!(lazy_node_group_source("punycode", false).is_some());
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
                    "Module",
                    "_cache",
                    "_extensions",
                    "_findPath",
                    "_nodeModulePaths",
                    "_resolveFilename",
                    "builtinModules",
                    "createRequire",
                    "findPackageJSON",
                    "globalPaths",
                    "isBuiltin",
                    "syncBuiltinESMExports",
                    "wrap",
                    "wrapper",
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
            "MessageChannel",
            "MessagePort",
            "BroadcastChannel",
            "WebSocket",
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
            "URLSearchParams",
            "installExport(urlMod",
        ] {
            assert!(
                !src.contains(node_only),
                "web globals must not install {node_only}"
            );
        }
    }

    #[test]
    fn asymmetric_crypto_is_in_both_factories() {
        for source in [NODE_COMPAT_FACTORY_SOURCE, NODE_COMPAT_LITE_FACTORY_SOURCE] {
            for name in [
                "generateKeyPairSync",
                "generateKeyPair",
                "diffieHellman",
                "toCryptoKey",
            ] {
                assert!(source.contains(name), "factory missing {name}");
            }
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

    #[test]
    fn lazy_core_and_group_sources_have_no_globals_and_cover_all_specifiers() {
        let core = NODE_COMPAT_CORE_FACTORY_SOURCE.trim();
        assert!(core.starts_with("(host, loadGroup, web) =>"));
        assert!(core.ends_with('}'));
        assert!(!core.contains("globalThis"));

        let shared_groups = [
            "stream",
            "fs",
            "child_process",
            "string_decoder",
            "assert",
            "console",
            "diagnostics_channel",
            "querystring",
            "constants",
            "module",
            "v8",
            "vm",
            "sea",
            "repl",
            "readline",
            "zlib",
            "tty",
            "worker_threads",
            "net",
            "tls",
            "dns",
            "http",
            "http2",
        ];
        let v8_only_groups: [&str; 0] = [];
        let mut combined_lite = core.to_owned();
        let mut combined_v8 = core.to_owned();
        for group in shared_groups {
            let v8_src = lazy_node_group_source(group, true).expect("v8 lazy group");
            let lite_src = lazy_node_group_source(group, false).expect("lite lazy group");
            assert_eq!(v8_src, lite_src);
            assert!(v8_src.starts_with("(deps) =>"));
            assert!(v8_src.ends_with('}'));
            assert!(
                !v8_src.contains("globalThis"),
                "lazy group {group} must not touch globalThis"
            );
            combined_lite.push_str(lite_src);
            combined_v8.push_str(v8_src);
        }
        for group in v8_only_groups {
            assert!(
                lazy_node_group_source(group, false).is_none(),
                "lite must omit v8-only group {group}"
            );
            let v8_src = lazy_node_group_source(group, true).expect("v8-only group");
            assert!(v8_src.starts_with("(deps) =>"));
            assert!(v8_src.ends_with('}'));
            assert!(
                !v8_src.contains("globalThis"),
                "lazy group {group} must not touch globalThis"
            );
            combined_v8.push_str(v8_src);
        }
        assert!(lazy_node_group_source("unknown", true).is_none());

        for specifier in crate::canonical::SUPPORTED_NODE_MODULES {
            assert!(
                combined_v8.contains(&format!("\"{specifier}\"")),
                "v8 lazy bundle missing {specifier}"
            );
        }
        for specifier in crate::canonical::SUPPORTED_LITE_NODE_MODULES {
            assert!(
                combined_lite.contains(&format!("\"{specifier}\"")),
                "lite lazy bundle missing {specifier}"
            );
        }
    }
}
