
    // -------------------------------------------------------------------------
    // WebSocket (WHATWG / WinterTC): RFC 6455 client over internal
    // `node:net` / `node:tls` / `node:crypto`, shared by both engines.
    // The constructor class is created by `bindWebSocketGlobals` once the
    // web-globals installer hands over its boot-captured `EventTarget` and
    // event constructors (the same late-binding pattern as `DOMException`),
    // so this module never reads a mutable realm binding at call time.
    // -------------------------------------------------------------------------
    const webSocketExports = (() => {
    const MAX_WS_MESSAGE_BYTES = 16 * 1024 * 1024;
    const MAX_WS_BUFFERED_BYTES = 32 * 1024 * 1024;
    const MAX_HANDSHAKE_BYTES = 16 * 1024;
    const MAX_WS_FRAGMENTS = 4096;
    const MAX_OPEN_WEBSOCKETS = 256;
    const MAX_SUBPROTOCOLS = 32;
    const MAX_SUBPROTOCOL_TOTAL_BYTES = 2048;
    const MAX_CONTROL_QUEUE = 1024;
    const MAX_SEND_QUEUE = 4096;
    const RX_SLAB_BYTES = 65536;
    const MAX_RX_SLABS = 512;
    const MAX_RX_BUFFERED_BYTES = 16 * 1024 * 1024 + 65536;
    const HANDSHAKE_TIMEOUT_MS = 30000;
    const CLOSE_TIMEOUT_MS = 5000;
    const PEER_CLOSE_FALLBACK_MS = 2000;
    const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    const SUBPROTOCOL_TOKEN_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

    const bootDefineProperty = objectDefineProperty;
    const bootArrayJoin = fnCallBind(Array.prototype.join);
    const bootArrayPush = fnCallBind(Array.prototype.push);
    const bootRegExpTest = fnCallBind(RegExp.prototype.test);
    const bootStringSplit = fnCallBind(String.prototype.split);
    const bootURLCtor = URL;
    const bootMathFloor = Math.floor;
    const bootMathPow = Math.pow;
    // `dateNow` is the boot-captured `Date.now` from `node_compat.js`.
    const bootWsNow = dateNow;
    // Boot-captured builtin resolver (core/eager factories both declare
    // the hoisted `getBuiltinModuleFn` in factory scope). Capturing the
    // binding itself here -- never the mutable `process.getBuiltinModule`
    // property -- keeps a guest overwrite of that property from
    // substituting the internal `node:net`/`node:tls` lookup.
    let bootGetBuiltinModule = null;
    try {
        bootGetBuiltinModule = getBuiltinModuleFn;
    } catch (_ignored) {
        bootGetBuiltinModule = null;
    }
    // Boot-captured `EventEmitter.prototype.on`: internal socket listener
    // registration must never dispatch through a guest-replaced method
    // property on the socket instance.
    let bootEeOn = null;
    try {
        bootEeOn = fnCallBind(EventEmitter.prototype.on);
    } catch (_ignored) {
        bootEeOn = null;
    }
    // Boot-captured timer functions from the frozen `node:timers` module.
    let bootTimerSetTimeout = null;
    let bootTimerClearTimeout = null;
    try {
        if (timersMod !== null && timersMod !== undefined) {
            if (typeof timersMod.setTimeout === "function") bootTimerSetTimeout = timersMod.setTimeout;
            if (typeof timersMod.clearTimeout === "function") bootTimerClearTimeout = timersMod.clearTimeout;
        }
    } catch (_ignored) {
        bootTimerSetTimeout = null;
        bootTimerClearTimeout = null;
    }
    // Boot-captured `Timeout.prototype.unref`: `timers.js` binds it at
    // `Timeout` class definition time into the factory-scope
    // `bootTimeoutUnref` (before any guest code runs, and without
    // creating a probe timer at boot -- creating one outside the
    // reactor panics on the V8 engine). Re-binding it here keeps a
    // later guest mutation of `Timeout.prototype.unref` from hijacking
    // internal timer unref.
    let bootTimerUnref = null;
    try {
        if (typeof bootTimeoutUnref === "function") bootTimerUnref = bootTimeoutUnref;
    } catch (_ignored) {
        bootTimerUnref = null;
    }
    // Boot-captured `URL.prototype` getters, bound once so URL parsing
    // never reads a mutable accessor at call time.
    function wsCaptureUrlGetter(name) {
        try {
            const desc = getOwnPropertyDescriptor(bootURLCtor.prototype, name);
            if (desc && typeof desc.get === "function") return fnCallBind(desc.get);
        } catch (_ignored) {}
        return null;
    }
    const bootUrlProtocolGet = wsCaptureUrlGetter("protocol");
    const bootUrlHashGet = wsCaptureUrlGetter("hash");
    const bootUrlUsernameGet = wsCaptureUrlGetter("username");
    const bootUrlPasswordGet = wsCaptureUrlGetter("password");
    const bootUrlHostGet = wsCaptureUrlGetter("host");
    const bootUrlPathnameGet = wsCaptureUrlGetter("pathname");
    const bootUrlSearchGet = wsCaptureUrlGetter("search");
    const bootUrlHostnameGet = wsCaptureUrlGetter("hostname");
    const bootUrlPortGet = wsCaptureUrlGetter("port");
    const bootUrlOriginGet = wsCaptureUrlGetter("origin");
    function wsUrlGet(bound, parsed) {
        // Boot-captured getters only: never fall back to the mutable
        // dynamic property accessor (a guest-replaced URL prototype getter
        // must not be consulted) and never swallow a getter failure into
        // that fallback. Callers that can tolerate a failure (origin)
        // catch explicitly at the call site.
        if (bound === null) {
            throw new makeTypeError("URL getter is unavailable");
        }
        return bound(parsed);
    }
    const bootBlobCtor = Blob;
    const blobArrayBufferBound = fnCallBind(bootBlobCtor.prototype.arrayBuffer);
    const TextDecoderCtor = web.encoding && web.encoding.TextDecoder;
    const fatalUtf8Decoder = typeof TextDecoderCtor === "function"
        ? new TextDecoderCtor("utf-8", { fatal: true })
        : null;
    const fatalDecodeBound = fatalUtf8Decoder !== null
        && typeof TextDecoderCtor.prototype.decode === "function"
        ? fnCallBind(TextDecoderCtor.prototype.decode)
        : null;

    let bootEventCtor = null;
    let bootMessageEventCtor = null;
    let bootCloseEventCtor = null;
    let bootErrorEventCtor = null;
    let bootDomExceptionCtor = null;
    let bootDispatchEvent = null;
    let bootAddEventListener = null;
    let bootRemoveEventListener = null;
    let WebSocketCtor = null;
    // Captured `node:net` / `node:tls` surface: connect functions and the
    // effective `Socket`/`TLSSocket` prototype methods (`write`, `end`,
    // `destroy`, `setTimeout`), bound once at WebSocket bind time (before
    // any user code runs) or lazily on first internal resolution. Every
    // internal socket call goes through these bound functions, never a
    // dynamic `socket.<method>(...)` property read.
    let bootNetConnect = null;
    let bootTlsConnect = null;
    let bootNetSocketWrite = null;
    let bootNetSocketEnd = null;
    let bootNetSocketDestroy = null;
    let bootNetSocketSetTimeout = null;
    let bootNetSocketResume = null;
    let bootTlsSocketWrite = null;
    let bootTlsSocketEnd = null;
    let bootTlsSocketDestroy = null;
    let bootTlsSocketSetTimeout = null;
    let bootTlsSocketResume = null;
    let bootNetCaptured = false;
    let bootTlsCaptured = false;

    function wsCaptureNetMethods(netModule) {
        if (bootNetCaptured || netModule === null || netModule === undefined) return;
        try {
            const proto = netModule.Socket ? netModule.Socket.prototype : null;
            if (proto !== null && proto !== undefined) {
                if (typeof proto.write === "function") bootNetSocketWrite = fnCallBind(proto.write);
                if (typeof proto.end === "function") bootNetSocketEnd = fnCallBind(proto.end);
                if (typeof proto.destroy === "function") bootNetSocketDestroy = fnCallBind(proto.destroy);
                if (typeof proto.setTimeout === "function") bootNetSocketSetTimeout = fnCallBind(proto.setTimeout);
                if (typeof proto.resume === "function") bootNetSocketResume = fnCallBind(proto.resume);
            }
            if (typeof netModule.connect === "function") bootNetConnect = netModule.connect;
            bootNetCaptured = bootNetSocketWrite !== null || bootNetConnect !== null;
        } catch (_ignored) {}
    }

    function wsCaptureTlsMethods(tlsModule) {
        if (bootTlsCaptured || tlsModule === null || tlsModule === undefined) return;
        try {
            const proto = tlsModule.TLSSocket ? tlsModule.TLSSocket.prototype : null;
            if (proto !== null && proto !== undefined) {
                if (typeof proto.write === "function") bootTlsSocketWrite = fnCallBind(proto.write);
                if (typeof proto.end === "function") bootTlsSocketEnd = fnCallBind(proto.end);
                if (typeof proto.destroy === "function") bootTlsSocketDestroy = fnCallBind(proto.destroy);
                if (typeof proto.setTimeout === "function") bootTlsSocketSetTimeout = fnCallBind(proto.setTimeout);
                if (typeof proto.resume === "function") bootTlsSocketResume = fnCallBind(proto.resume);
            }
            if (typeof tlsModule.connect === "function") bootTlsConnect = tlsModule.connect;
            bootTlsCaptured = bootTlsSocketWrite !== null || bootTlsConnect !== null;
        } catch (_ignored) {}
    }

    function wsSocketBound(state, netFn, tlsFn) {
        if (state !== null && state !== undefined && state.secure && tlsFn !== null) return tlsFn;
        return netFn;
    }
    function wsSocketWriteBound(state) { return wsSocketBound(state, bootNetSocketWrite, bootTlsSocketWrite); }
    function wsSocketEndBound(state) { return wsSocketBound(state, bootNetSocketEnd, bootTlsSocketEnd); }
    function wsSocketDestroyBound(state) { return wsSocketBound(state, bootNetSocketDestroy, bootTlsSocketDestroy); }
    function wsSocketSetTimeoutBound(state) { return wsSocketBound(state, bootNetSocketSetTimeout, bootTlsSocketSetTimeout); }
    function wsSocketResumeBound(state) { return wsSocketBound(state, bootNetSocketResume, bootTlsSocketResume); }

    function wsUnrefTimer(id) {
        if (id === null || id === undefined || bootTimerUnref === null) return;
        // Only the boot-captured `Timeout.prototype.unref` (bound in
        // `timers.js` at class definition time) is ever invoked. Never lazily read
        // `unref` off a later timer's prototype: guest code could have
        // replaced `Timeout.prototype.unref` by then.
        try {
            bootTimerUnref(id);
        } catch (_ignored) {}
    }

    function wsSocketOn(state, socket, eventName, handler) {
        if (bootEeOn === null) throw new makeTypeError("WebSocket socket listener registration is unavailable");
        bootEeOn(socket, eventName, handler);
        if (eventName === "data") {
            // `Readable.prototype.on("data")` also starts flowing; the
            // boot-captured `EventEmitter.prototype.on` deliberately
            // bypasses that override (so a guest-replaced `on` cannot
            // steal the listener), so start flowing explicitly through
            // the captured `resume` instead.
            try {
                const resumeBound = wsSocketResumeBound(state);
                if (resumeBound !== null) resumeBound(socket);
            } catch (_ignored) {}
        }
    }

    const kWebSocketState = new makeWeakMap();
    const kWebSocketBrand = Symbol("webSocketBrand");
    let activeWebSockets = 0;
    let cachedNetMod = null;
    let cachedTlsMod = null;

    // Internal `node:net` / `node:tls` are resolved through the same
    // blocklist-aware builtin lookup embedders use, so a blocked module
    // fails closed instead of being bypassed by this internal consumer.
    function resolveWebSocketBuiltin(specifier) {
        try {
            if (bootGetBuiltinModule !== null && typeof bootGetBuiltinModule === "function") {
                return bootGetBuiltinModule(specifier);
            }
        } catch (_ignored) {
            return undefined;
        }
        // Deliberately no fallback to the mutable `process.getBuiltinModule`
        // property: a guest overwrite there must never widen or substitute
        // this internal lookup (blocked builtins fail closed).
        return undefined;
    }

    function wsDomException(message, name) {
        const Ctor = bootDomExceptionCtor !== null ? bootDomExceptionCtor : resolvedDOMException;
        if (typeof Ctor === "function") {
            try {
                return new Ctor(message, name);
            } catch (_ignored) {
                // Fall through to the plain-Error shape below.
            }
        }
        const err = new makeError(message);
        bootDefineProperty(err, "name", {
            __proto__: null,
            value: name,
            writable: true,
            configurable: true,
            enumerable: false,
        });
        return err;
    }

    function wsUtf8ByteLength(str, limit) {
        let bytes = 0;
        for (let i = 0; i < str.length; i++) {
            const c = bootStringCharCodeAt(str, i);
            if (c < 0x80) {
                bytes += 1;
            } else if (c < 0x800) {
                bytes += 2;
            } else if (c >= 0xd800 && c <= 0xdbff) {
                const next = i + 1 < str.length ? bootStringCharCodeAt(str, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    i += 1;
                } else {
                    bytes += 3;
                }
            } else {
                bytes += 3;
            }
            if (bytes > limit) return bytes;
        }
        return bytes;
    }

    function wsFatalDecode(bytes) {
        if (fatalDecodeBound === null) {
            throw new makeTypeError("TextDecoder is unavailable");
        }
        return fatalDecodeBound(fatalUtf8Decoder, bytes);
    }

    function wsHasCtl(str) {
        for (let i = 0; i < str.length; i++) {
            const c = bootStringCharCodeAt(str, i);
            if (c < 0x20 || c === 0x7f) return true;
        }
        return false;
    }

    function wsHasCtlOrSpace(str) {
        for (let i = 0; i < str.length; i++) {
            const c = bootStringCharCodeAt(str, i);
            if (c <= 0x20 || c === 0x7f) return true;
        }
        return false;
    }

    // Trim optional whitespace (SP / HTAB only, never Unicode whitespace)
    // from a header field value or token.
    function wsTrimOwsText(str) {
        let start = 0;
        let end = str.length;
        while (start < end) {
            const c = bootStringCharCodeAt(str, start);
            if (c !== 0x20 && c !== 0x09) break;
            start += 1;
        }
        while (end > start) {
            const c = bootStringCharCodeAt(str, end - 1);
            if (c !== 0x20 && c !== 0x09) break;
            end -= 1;
        }
        return start === 0 && end === str.length ? str : stringSlice(str, start, end);
    }

    function wsRandomBytes(size) {
        const raw = cryptoMod.randomBytes(size);
        return copyUint8ArrayExact(raw);
    }

    function wsBase64(bytes) {
        return host.bufferEncode(bytes, "base64");
    }

    // Pure-JS SHA-1 fallback: the shared `node:crypto` surface currently
    // refuses the "sha1" algorithm on both engines, but RFC 6455 requires
    // it for `Sec-WebSocket-Accept`. The input is the fixed-length ASCII
    // concatenation of the base64 key and the protocol GUID.
    function wsPureSha1Base64(text) {
        const bytes = [];
        for (let i = 0; i < text.length; i++) {
            bootArrayPush(bytes, bootStringCharCodeAt(text, i) & 0xff);
        }
        const totalBits = bytes.length * 8;
        bootArrayPush(bytes, 0x80);
        while (bytes.length % 64 !== 56) bootArrayPush(bytes, 0);
        for (let shift = 56; shift >= 0; shift -= 8) {
            bootArrayPush(bytes, bootMathFloor(totalBits / bootMathPow(2, shift)) & 0xff);
        }
        let h0 = 0x67452301;
        let h1 = 0xefcdab89;
        let h2 = 0x98badcfe;
        let h3 = 0x10325476;
        let h4 = 0xc3d2e1f0;
        const w = new makeInt32Array(80);
        const rotl = (x, n) => (x << n) | (x >>> (32 - n));
        for (let block = 0; block < bytes.length; block += 64) {
            for (let i = 0; i < 16; i++) {
                const o = block + i * 4;
                w[i] = (bytes[o] << 24) | (bytes[o + 1] << 16) | (bytes[o + 2] << 8) | bytes[o + 3];
            }
            for (let i = 16; i < 80; i++) {
                w[i] = rotl(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
            }
            let a = h0;
            let b = h1;
            let c = h2;
            let d = h3;
            let e = h4;
            for (let i = 0; i < 80; i++) {
                let f;
                let k;
                if (i < 20) {
                    f = (b & c) | ((~b) & d);
                    k = 0x5a827999;
                } else if (i < 40) {
                    f = b ^ c ^ d;
                    k = 0x6ed9eba1;
                } else if (i < 60) {
                    f = (b & c) | (b & d) | (c & d);
                    k = 0x8f1bbcdc;
                } else {
                    f = b ^ c ^ d;
                    k = 0xca62c1d6;
                }
                const temp = (rotl(a, 5) + f + e + k + w[i]) | 0;
                e = d;
                d = c;
                c = rotl(b, 30);
                b = a;
                a = temp;
            }
            h0 = (h0 + a) | 0;
            h1 = (h1 + b) | 0;
            h2 = (h2 + c) | 0;
            h3 = (h3 + d) | 0;
            h4 = (h4 + e) | 0;
        }
        const out = new makeUint8Array(20);
        const words = [h0, h1, h2, h3, h4];
        for (let i = 0; i < 5; i++) {
            out[i * 4] = (words[i] >>> 24) & 0xff;
            out[i * 4 + 1] = (words[i] >>> 16) & 0xff;
            out[i * 4 + 2] = (words[i] >>> 8) & 0xff;
            out[i * 4 + 3] = words[i] & 0xff;
        }
        return wsBase64(out);
    }

    function wsAcceptForKey(key) {
        try {
            const hash = cryptoMod.createHash("sha1");
            hash.update(key + WS_GUID, "utf8");
            return wsBase64(hash.digest());
        } catch (_ignored) {
            return wsPureSha1Base64(key + WS_GUID);
        }
    }

    function wsParseUrl(rawUrl) {
        if (typeof rawUrl === "symbol") {
            throw new makeTypeError("WebSocket constructor: url must be a string");
        }
        const urlText = stringCoerce(rawUrl);
        if (urlText.length > 65536 || wsHasCtl(urlText)) {
            throw wsDomException("Failed to construct 'WebSocket': The URL '" + urlText + "' is invalid.", "SyntaxError");
        }
        let parsed;
        try {
            parsed = new bootURLCtor(urlText);
        } catch (_ignored) {
            throw wsDomException("Failed to construct 'WebSocket': The URL '" + urlText + "' is invalid.", "SyntaxError");
        }
        const scheme = wsUrlGet(bootUrlProtocolGet, parsed);
        let secure = false;
        let wsScheme = "";
        if (scheme === "ws:" || scheme === "http:") {
            wsScheme = "ws";
        } else if (scheme === "wss:" || scheme === "https:") {
            wsScheme = "wss";
            secure = true;
        } else {
            throw wsDomException(
                "Failed to construct 'WebSocket': The URL's scheme must be either 'ws' or 'wss'. '" + urlText + "' is not allowed.",
                "SyntaxError",
            );
        }
        if (wsUrlGet(bootUrlHashGet, parsed) !== "" || stringIndexOf(urlText, "#") !== -1) {
            throw wsDomException("Failed to construct 'WebSocket': URL must not contain a fragment.", "SyntaxError");
        }
        if (wsUrlGet(bootUrlUsernameGet, parsed) !== "" || wsUrlGet(bootUrlPasswordGet, parsed) !== "") {
            throw wsDomException("Failed to construct 'WebSocket': URL must not contain credentials.", "SyntaxError");
        }
        const hostHeader = wsUrlGet(bootUrlHostGet, parsed);
        const rawPathname = wsUrlGet(bootUrlPathnameGet, parsed);
        const pathname = rawPathname === "" ? "/" : rawPathname;
        const target = pathname + wsUrlGet(bootUrlSearchGet, parsed);
        if (wsHasCtlOrSpace(hostHeader) || wsHasCtlOrSpace(target)) {
            throw wsDomException("Failed to construct 'WebSocket': The URL '" + urlText + "' is invalid.", "SyntaxError");
        }
        let hostname = wsUrlGet(bootUrlHostnameGet, parsed);
        if (stringStartsWith(hostname, "[") && stringEndsWith(hostname, "]")) {
            hostname = stringSlice(hostname, 1, hostname.length - 1);
        }
        const portText = wsUrlGet(bootUrlPortGet, parsed);
        const portNum = portText === "" ? (secure ? 443 : 80) : bootNumberParseInt(portText, 10);
        const canonical = wsScheme + "://" + hostHeader + target;
        let origin = "";
        try {
            origin = wsUrlGet(bootUrlOriginGet, new bootURLCtor(canonical));
        } catch (_ignored) {
            origin = wsScheme + "://" + hostHeader;
        }
        return {
            canonical,
            origin,
            secure,
            hostHeader,
            hostname,
            port: portNum,
            target,
        };
    }

    function wsParseProtocols(rawProtocols) {
        if (rawProtocols === undefined) return [];
        let items = [];
        if (typeof rawProtocols === "string") {
            items = [rawProtocols];
        } else if (rawProtocols !== null && (typeof rawProtocols === "object" || typeof rawProtocols === "function")) {
            const iteratorMethod = rawProtocols[symbolIterator];
            if (typeof iteratorMethod !== "function") {
                throw new makeTypeError("WebSocket constructor: protocols must be a string or a sequence of strings");
            }
            let iterator = null;
            try {
                iterator = reflectApplyIntrinsic(iteratorMethod, rawProtocols, []);
                if (iterator === null || (typeof iterator !== "object" && typeof iterator !== "function")) {
                    throw new makeTypeError("WebSocket constructor: protocols iterator must be an object");
                }
                const nextMethod = iterator.next;
                if (typeof nextMethod !== "function") {
                    throw new makeTypeError("WebSocket constructor: protocols iterator must have a next method");
                }
                for (;;) {
                    const step = reflectApplyIntrinsic(nextMethod, iterator, []);
                    if (step === null || (typeof step !== "object" && typeof step !== "function")) {
                        throw new makeTypeError("WebSocket constructor: protocols iterator result must be an object");
                    }
                    if (step.done) break;
                    if (items.length >= MAX_SUBPROTOCOLS) {
                        throw wsDomException("Failed to construct 'WebSocket': too many subprotocols.", "SyntaxError");
                    }
                    bootArrayPush(items, step.value);
                }
            } catch (err) {
                if (iterator !== null && typeof iterator.return === "function") {
                    try {
                        reflectApplyIntrinsic(iterator.return, iterator, []);
                    } catch (_ignored) {}
                }
                throw err;
            }
        } else {
            throw new makeTypeError("WebSocket constructor: protocols must be a string or a sequence of strings");
        }
        const seen = new makeSet();
        const protocols = [];
        let total = 0;
        for (let i = 0; i < items.length; i++) {
            const item = items[i];
            if (typeof item === "symbol") {
                throw new makeTypeError("WebSocket constructor: subprotocol must be a string");
            }
            const protocol = stringCoerce(item);
            if (!bootRegExpTest(SUBPROTOCOL_TOKEN_RE, protocol)) {
                throw wsDomException("Failed to construct 'WebSocket': '" + protocol + "' is not a valid subprotocol.", "SyntaxError");
            }
            if (setHas(seen, protocol)) {
                throw wsDomException("Failed to construct 'WebSocket': duplicate subprotocol '" + protocol + "'.", "SyntaxError");
            }
            setAdd(seen, protocol);
            total += protocol.length;
            if (total > MAX_SUBPROTOCOL_TOTAL_BYTES) {
                throw wsDomException("Failed to construct 'WebSocket': subprotocols exceed the maximum length.", "SyntaxError");
            }
            bootArrayPush(protocols, protocol);
        }
        return protocols;
    }

    function wsRequireState(self) {
        const state = weakMapGet(kWebSocketState, self);
        if (!state || state.brand !== kWebSocketBrand) {
            throw new makeTypeError("Illegal invocation: object is not a WebSocket");
        }
        return state;
    }

    function wsFireEvent(state, event) {
        // `on*` handlers are real EventTarget listeners (see
        // `wsSetEventHandler`), so dispatching alone delivers to them in
        // registration order and honours `stopImmediatePropagation()`.
        if (bootDispatchEvent !== null) {
            try {
                bootDispatchEvent(state.self, event);
            } catch (_ignored) {
                // Listener failures are reported by the EventTarget layer.
            }
        }
    }

    function wsSetEventHandler(state, slotName, type, listener) {
        const slot = state.handlers[slotName];
        const fn = typeof listener === "function" ? listener : null;
        slot.fn = fn;
        if (fn !== null) {
            if (slot.wrapper === null) {
                const wrapper = (event) => {
                    const current = slot.fn;
                    if (typeof current === "function") {
                        reflectApplyIntrinsic(current, state.self, [event]);
                    }
                };
                slot.wrapper = wrapper;
                if (bootAddEventListener !== null) {
                    bootAddEventListener(state.self, type, wrapper);
                } else if (typeof state.self.addEventListener === "function") {
                    state.self.addEventListener(type, wrapper);
                }
            }
        } else if (slot.wrapper !== null) {
            if (bootRemoveEventListener !== null) {
                bootRemoveEventListener(state.self, type, slot.wrapper);
            } else if (typeof state.self.removeEventListener === "function") {
                state.self.removeEventListener(type, slot.wrapper);
            }
            slot.wrapper = null;
        }
    }

    function wsGetEventHandler(state, slotName) {
        return state.handlers[slotName].fn;
    }

    function wsClearTimer(state, key) {
        const entry = state.timers[key];
        if (!entry) return;
        state.timers[key] = null;
        if (entry.kind === "timer") {
            try {
                const clearFn = bootTimerClearTimeout !== null ? bootTimerClearTimeout
                    : (timersMod !== null && typeof timersMod.clearTimeout === "function" ? timersMod.clearTimeout : null);
                if (clearFn !== null) clearFn(entry.id);
            } catch (_ignored) {}
        } else if (entry.kind === "socket" && state.socket !== null) {
            try {
                const bound = wsSocketSetTimeoutBound(state);
                if (bound !== null) bound(state.socket, 0);
            } catch (_ignored) {}
        }
    }

    // Arms a timer and reports success. The `node:timers` path is tried
    // first; the socket-timeout fallback tracks an absolute wall-clock
    // deadline (boot-captured `Date.now`) and re-arms for the remaining
    // idle time instead of letting socket activity reset it forever
    // (slowloris). Returns `false` when neither path could be armed so
    // callers can roll back counters / sockets instead of leaking.
    function wsArmTimer(state, key, fn, ms) {
        wsClearTimer(state, key);
        let setFn = bootTimerSetTimeout;
        if (setFn === null && timersMod !== null && typeof timersMod.setTimeout === "function") {
            setFn = timersMod.setTimeout;
        }
        if (setFn !== null) {
            try {
                const id = setFn(fn, ms);
                wsUnrefTimer(id);
                state.timers[key] = { kind: "timer", id };
                return true;
            } catch (_ignored) {
                // Fall through to the socket-timeout fallback.
            }
        }
        if (state.socket !== null) {
            const bound = wsSocketSetTimeoutBound(state);
            if (bound !== null) {
                const entry = { kind: "socket", id: null, deadline: bootWsNow() + ms, fn, ms };
                const wrapped = () => {
                    if (state.timers[key] !== entry) return;
                    const remaining = entry.deadline - bootWsNow();
                    if (remaining > 0) {
                        try {
                            bound(state.socket, remaining, wrapped);
                        } catch (_ignored) {
                            if (state.timers[key] === entry) state.timers[key] = null;
                        }
                        return;
                    }
                    state.timers[key] = null;
                    try {
                        fn();
                    } catch (_ignored) {}
                };
                try {
                    bound(state.socket, ms, wrapped);
                    state.timers[key] = entry;
                    return true;
                } catch (_ignored) {}
            }
        }
        return false;
    }

    function wsClearAllTimers(state) {
        wsClearTimer(state, "handshake");
        wsClearTimer(state, "close");
    }

    function wsDestroySocket(state) {
        const socket = state.socket;
        state.socket = null;
        if (socket !== null) {
            try {
                const bound = wsSocketDestroyBound(state);
                if (bound !== null) bound(socket);
            } catch (_ignored) {}
        }
    }

    function wsFinalize(state, wasClean, code, reason, fireError) {
        if (state.finalized) return;
        state.finalized = true;
        state.readyState = 3;
        wsClearAllTimers(state);
        if (activeWebSockets > 0) activeWebSockets -= 1;
        if (fireError && bootErrorEventCtor !== null) {
            wsFireEvent(state, new bootErrorEventCtor("error", {
                __proto__: null,
                message: "WebSocket connection failed",
            }));
        }
        if (bootCloseEventCtor !== null) {
            wsFireEvent(state, new bootCloseEventCtor("close", {
                __proto__: null,
                wasClean,
                code,
                reason,
            }));
        }
    }

    function wsEncodeFrame(fin, opcode, payload) {
        const payloadLen = taByteLengthOf(payload);
        const mask = wsRandomBytes(4);
        let headerLen = 2;
        if (payloadLen >= 126 && payloadLen <= 65535) headerLen += 2;
        else if (payloadLen > 65535) headerLen += 8;
        const frame = new makeUint8Array(headerLen + 4 + payloadLen);
        frame[0] = (fin ? 0x80 : 0) | (opcode & 0x0f);
        let offset = 1;
        if (payloadLen < 126) {
            frame[offset++] = 0x80 | payloadLen;
        } else if (payloadLen <= 65535) {
            frame[offset++] = 0x80 | 126;
            frame[offset++] = (payloadLen >> 8) & 0xff;
            frame[offset++] = payloadLen & 0xff;
        } else {
            frame[offset++] = 0x80 | 127;
            let remaining = payloadLen;
            for (let shift = 56; shift >= 0; shift -= 8) {
                const divisor = bootMathPow(256, shift / 8);
                frame[offset++] = bootMathFloor(remaining / divisor) & 0xff;
                remaining = remaining % divisor;
            }
        }
        frame[offset++] = mask[0];
        frame[offset++] = mask[1];
        frame[offset++] = mask[2];
        frame[offset++] = mask[3];
        for (let i = 0; i < payloadLen; i++) {
            frame[offset++] = payload[i] ^ mask[i & 3];
        }
        return frame;
    }

    // Writes `frame` through the boot-captured socket `write` and reports
    // whether the write completed cleanly (`err` argument of the write
    // callback, or a synchronous throw / missing socket).
    function wsWriteFrameResult(state, frame, callback) {
        const socket = state.socket;
        if (socket === null) {
            if (typeof callback === "function") callback(false);
            return;
        }
        let settled = false;
        const done = (err) => {
            if (settled) return;
            settled = true;
            if (typeof callback === "function") callback(err === null || err === undefined);
        };
        try {
            const bound = wsSocketWriteBound(state);
            if (bound === null) throw new makeTypeError("WebSocket socket write is unavailable");
            bound(socket, frame, done);
        } catch (_ignored) {
            done(true);
        }
    }

    function wsWriteFrame(state, frame, callback) {
        wsWriteFrameResult(state, frame, () => {
            if (typeof callback === "function") callback();
        });
    }

    function wsFailConnection(state, wireCode) {
        if (state.finalized || state.failing || state.deferredFinalizePending) return;
        state.failing = true;
        wsClearTimer(state, "handshake");
        wsClearTimer(state, "close");
        state.readyState = 2;
        const finish = () => {
            wsDestroySocket(state);
            wsFinalize(state, false, 1006, "", true);
        };
        if (wireCode !== null && state.wasOpen && state.socket !== null) {
            const payload = new makeUint8Array(2);
            payload[0] = (wireCode >> 8) & 0xff;
            payload[1] = wireCode & 0xff;
            let frame = null;
            try {
                frame = wsEncodeFrame(true, 0x8, payload);
            } catch (_ignored) {
                finish();
                return;
            }
            wsWriteFrame(state, frame, finish);
        } else {
            finish();
        }
    }

    function wsOnSocketGone(state) {
        if (state.finalized) return;
        if (state.deferredFinalizePending) return;
        if (state.pendingPeerClose !== null) {
            const pending = state.pendingPeerClose;
            state.pendingPeerClose = null;
            wsClearAllTimers(state);
            wsDestroySocket(state);
            // A server-initiated close is clean only when BOTH the
            // echo Close frame write completed (`peerCloseEchoDone`)
            // AND it completed without error (`peerCloseEchoOk`) AND
            // the transport then closed. A socket that dies/errors
            // while the echo write is in flight, or whose write
            // callback reported an error, is an abnormal closure.
            if (state.peerCloseEchoDone && state.peerCloseEchoOk) {
                wsFinalize(state, true, pending.code, pending.reason, false);
            } else {
                wsFinalize(state, false, 1006, "", false);
            }
            return;
        }
        if (state.peerCloseDeferred !== null) {
            const deferred = state.peerCloseDeferred;
            state.peerCloseDeferred = null;
            wsClearAllTimers(state);
            wsDestroySocket(state);
            // The peer's Close arrived while our own (queued) Close
            // had not been written yet, and the transport died before
            // that write completed: both endpoints have NOT sent a
            // Close frame, so this cannot be a clean close.
            if (state.clientCloseSent) {
                wsFinalize(state, true, deferred.code, deferred.reason, false);
            } else {
                wsFinalize(state, false, 1006, "", false);
            }
            return;
        }
        if (state.failing) {
            wsDestroySocket(state);
            wsFinalize(state, false, 1006, "", true);
            return;
        }
        if (state.peerCloseReceived) {
            wsDestroySocket(state);
            return;
        }
        if (state.readyState === 2) {
            wsClearAllTimers(state);
            wsDestroySocket(state);
            wsFinalize(state, false, 1006, "", true);
            return;
        }
        wsFailConnection(state, null);
    }

    // --- Incremental receive queue (64 KiB slab coalescing) -----------------
    // Incoming chunks (which may be as small as a single TLS record byte)
    // are copied into the tail slab's free space before a new fixed
    // `RX_SLAB_BYTES` slab is allocated, so a 16 MiB message arriving as
    // millions of 1-byte chunks occupies ~256 slabs with no per-chunk
    // object explosion and no O(N) compaction copying. Total buffered
    // bytes and live slab count are hard-capped.
    function wsRxAppend(state, bytes) {
        if (bytes.length === 0) return true;
        if (state.rxTotal + bytes.length > MAX_RX_BUFFERED_BYTES) {
            wsFailConnection(state, 1009);
            return false;
        }
        let offset = 0;
        while (offset < bytes.length) {
            const slabs = state.rxSlabs;
            const lastIdx = slabs.length - 1;
            const last = lastIdx >= state.rxHead ? slabs[lastIdx] : undefined;
            if (last !== undefined && last !== null && last.len < RX_SLAB_BYTES) {
                const take = mathMin(RX_SLAB_BYTES - last.len, bytes.length - offset);
                typedArraySet(last.buf, uint8ViewSlice(bytes, offset, offset + take), last.len);
                last.len += take;
                offset += take;
                state.rxTotal += take;
                continue;
            }
            if (slabs.length - state.rxHead >= MAX_RX_SLABS) {
                wsFailConnection(state, 1009);
                return false;
            }
            bootArrayPush(slabs, { buf: new makeUint8Array(RX_SLAB_BYTES), len: 0 });
        }
        return true;
    }

    function wsRxPeek(state, index) {
        let pos = index;
        for (let i = state.rxHead; i < state.rxSlabs.length; i++) {
            const slab = state.rxSlabs[i];
            if (slab === undefined || slab === null) continue;
            const start = i === state.rxHead ? state.rxHeadOff : 0;
            const avail = slab.len - start;
            if (pos < avail) return slab.buf[start + pos];
            pos -= avail;
        }
        return -1;
    }

    function wsRxAdvance(state, count) {
        let remaining = count;
        while (remaining > 0 && state.rxHead < state.rxSlabs.length) {
            const slab = state.rxSlabs[state.rxHead];
            if (slab === undefined || slab === null) {
                state.rxHead += 1;
                state.rxHeadOff = 0;
                continue;
            }
            const avail = slab.len - state.rxHeadOff;
            if (remaining < avail) {
                state.rxHeadOff += remaining;
                remaining = 0;
            } else {
                remaining -= avail;
                state.rxSlabs[state.rxHead] = undefined;
                state.rxHead += 1;
                state.rxHeadOff = 0;
            }
        }
        state.rxTotal -= count;
        if (state.rxTotal < 0) state.rxTotal = 0;
        if (state.rxHead >= 256) {
            const kept = [];
            for (let i = state.rxHead; i < state.rxSlabs.length; i++) {
                bootArrayPush(kept, state.rxSlabs[i]);
            }
            state.rxSlabs = kept;
            state.rxHead = 0;
        }
    }

    function wsRxRead(state, count) {
        const out = new makeUint8Array(count);
        let filled = 0;
        while (filled < count && state.rxHead < state.rxSlabs.length) {
            // Invariant: the slab at `rxHead` is never null/undefined
            // (`wsRxAdvance` clears a slab only while advancing past it),
            // so no null-slab skip is needed here.
            const slab = state.rxSlabs[state.rxHead];
            const avail = slab.len - state.rxHeadOff;
            const take = mathMin(avail, count - filled);
            if (take > 0) {
                typedArraySet(out, uint8ViewSlice(slab.buf, state.rxHeadOff, state.rxHeadOff + take), filled);
                filled += take;
            }
            wsRxAdvance(state, take);
        }
        return out;
    }

    function wsDeliverMessage(state, opcode, payload) {
        let data;
        if (opcode === 0x1) {
            try {
                data = wsFatalDecode(payload);
            } catch (_ignored) {
                wsFailConnection(state, 1007);
                return;
            }
        } else if (state.binaryType === "arraybuffer") {
            data = taBufferOf(payload);
        } else {
            data = createBlobFromPrivateBytes(payload, "");
        }
        wsFireEvent(state, new bootMessageEventCtor("message", {
            __proto__: null,
            data,
            origin: state.origin,
        }));
    }

    function wsHandleCloseFrame(state, payload) {
        if (payload.length === 1) {
            wsFailConnection(state, 1002);
            return;
        }
        let code = 1005;
        let reason = "";
        if (payload.length >= 2) {
            code = (payload[0] << 8) | payload[1];
            const allowed = code === 1000 || code === 1001 || code === 1002 || code === 1003
                || code === 1007 || code === 1008 || code === 1009 || code === 1010
                || code === 1011 || code === 1012 || code === 1013 || code === 1014
                || (code >= 3000 && code <= 4999);
            if (!allowed) {
                wsFailConnection(state, 1002);
                return;
            }
            if (payload.length > 2) {
                try {
                    reason = wsFatalDecode(uint8ViewSlice(payload, 2, payload.length));
                } catch (_ignored) {
                    wsFailConnection(state, 1007);
                    return;
                }
            }
        }
        const wasClosing = state.readyState === 2;
        state.peerCloseReceived = true;
        if (wasClosing) {
            if (state.pendingPeerClose !== null) {
                // Server-initiated close (echo in flight or done): a
                // further Close finalizes with the original
                // code/reason, but only as clean when the echo write
                // both completed and succeeded.
                const pending = state.pendingPeerClose;
                state.pendingPeerClose = null;
                wsClearAllTimers(state);
                wsDestroySocket(state);
                if (state.peerCloseEchoDone && state.peerCloseEchoOk) {
                    wsFinalize(state, true, pending.code, pending.reason, false);
                } else {
                    wsFinalize(state, false, 1006, "", false);
                }
                return;
            }
            if (!state.clientCloseSent) {
                if (state.closeQueued) {
                    // Client-initiated close whose Close frame is still
                    // queued behind `sendChain` (queued sends ahead of
                    // it have not been written yet). Per RFC 6455
                    // section 7.1.5 a clean close requires BOTH
                    // endpoints to have sent and received a Close
                    // frame, so do NOT finalize yet: defer until the
                    // queued sends drain and the client's Close frame
                    // is actually written (`state.clientCloseSent`),
                    // which is where `peerCloseDeferred` is consumed.
                    // `wsSendTaskAllowed` still drains those pre-close
                    // sends while the deferral is pending, and a
                    // failed send fails the connection uncleanly.
                    if (state.peerCloseDeferred === null) {
                        state.peerCloseDeferred = { code, reason };
                    }
                    return;
                }
                wsFailConnection(state, null);
                return;
            }
            // Client's Close frame was actually written and the peer's
            // Close frame arrived: the handshake completed cleanly.
            wsClearAllTimers(state);
            wsDestroySocket(state);
            wsFinalize(state, true, code, reason, false);
            return;
        }
        // Server-initiated close while OPEN: echo the Close frame, wait
        // for the write to complete (and the socket to end, bounded by a
        // fallback timer), and only then report a clean close. A failed
        // echo write is reported as an abnormal closure.
        // The deadline is armed BEFORE the echo write is issued: arming
        // it only in the write callback would leave a stalled write
        // (whose callback never runs) in CLOSING forever, retaining the
        // socket and its active-connection slot. On expiry, a
        // not-yet-successful echo finalizes abnormally (1006), while a
        // successful echo that is merely still waiting for peer TCP
        // FIN/EOF finalizes cleanly with the peer's code/reason.
        state.readyState = 2;
        state.pendingPeerClose = { code, reason };
        state.peerCloseEchoDone = false;
        state.peerCloseEchoOk = false;
        const finishAbnormal = () => {
            if (state.finalized) return;
            state.pendingPeerClose = null;
            wsClearAllTimers(state);
            wsDestroySocket(state);
            wsFinalize(state, false, 1006, "", false);
        };
        const finishOnDeadline = () => {
            if (state.finalized) return;
            const pendingNow = state.pendingPeerClose;
            if (pendingNow === null) return;
            state.pendingPeerClose = null;
            wsDestroySocket(state);
            if (state.peerCloseEchoDone && state.peerCloseEchoOk) {
                wsFinalize(state, true, pendingNow.code, pendingNow.reason, false);
            } else {
                wsFinalize(state, false, 1006, "", false);
            }
        };
        let frame = null;
        try {
            frame = wsEncodeFrame(true, 0x8, payload);
        } catch (_ignored) {
            finishAbnormal();
            return;
        }
        const socket = state.socket;
        // `wsArmTimer` clears any previous "close" timer first.
        let armed = false;
        try {
            armed = wsArmTimer(state, "close", finishOnDeadline, PEER_CLOSE_FALLBACK_MS);
        } catch (_ignored) {
            armed = false;
        }
        if (!armed) {
            finishAbnormal();
            return;
        }
        wsWriteFrameResult(state, frame, (ok) => {
            // Once finalized (e.g. by the deadline above while this
            // write was stalled), a late callback is a clean no-op:
            // do not record echo success, end the destroyed socket,
            // re-arm, or finalize/decrement active connections again
            // (`wsFinalize`'s own guard is the backstop, and
            // `wsOnSocketGone`/`wsOnSocketData` no-op once finalized).
            if (state.finalized) return;
            if (state.pendingPeerClose === null) return;
            // Record completion explicitly BEFORE any finalize path so
            // `wsOnSocketGone` can gate `wasClean` on both flags: a
            // socket dying before this callback runs leaves
            // `peerCloseEchoDone === false` and is reported unclean.
            state.peerCloseEchoDone = true;
            state.peerCloseEchoOk = ok;
            if (!ok) {
                finishAbnormal();
                return;
            }
            if (socket !== null && state.socket === socket) {
                try {
                    const endBound = wsSocketEndBound(state);
                    if (endBound !== null) endBound(socket);
                } catch (_ignored) {}
            }
            // The pre-write deadline remains in force while waiting
            // for peer FIN/EOF; do not re-arm (extend) it here.
        });
    }

    function wsHandleFrame(state, fin, opcode, payload) {
        if (opcode === 0x8) {
            wsHandleCloseFrame(state, payload);
            return;
        }
        if (opcode === 0x9) {
            if (state.readyState !== 1) return;
            if (state.controlPending >= MAX_CONTROL_QUEUE) {
                wsFailConnection(state, 1009);
                return;
            }
            state.controlPending += 1;
            let pongFrame = null;
            try {
                pongFrame = wsEncodeFrame(true, 0xa, payload);
            } catch (_ignored) {
                if (state.controlPending > 0) state.controlPending -= 1;
                wsFailConnection(state, null);
                return;
            }
            wsWriteFrame(state, pongFrame, () => {
                if (state.controlPending > 0) state.controlPending -= 1;
            });
            return;
        }
        if (opcode === 0xa) {
            return;
        }
        if (opcode === 0x1 || opcode === 0x2) {
            if (state.frag !== null) {
                wsFailConnection(state, 1002);
                return;
            }
            if (fin) {
                wsDeliverMessage(state, opcode, payload);
            } else {
                state.frag = { opcode, chunks: [payload], total: payload.length, count: 1 };
            }
            return;
        }
        // Continuation frame.
        const frag = state.frag;
        if (frag === null) {
            wsFailConnection(state, 1002);
            return;
        }
        frag.count += 1;
        if (frag.count > MAX_WS_FRAGMENTS) {
            wsFailConnection(state, 1009);
            return;
        }
        frag.total += payload.length;
        if (frag.total > MAX_WS_MESSAGE_BYTES) {
            wsFailConnection(state, 1009);
            return;
        }
        bootArrayPush(frag.chunks, payload);
        if (fin) {
            const assembled = new makeUint8Array(frag.total);
            let offset = 0;
            for (let i = 0; i < frag.chunks.length; i++) {
                typedArraySet(assembled, frag.chunks[i], offset);
                offset += frag.chunks[i].length;
            }
            const messageOpcode = frag.opcode;
            state.frag = null;
            wsDeliverMessage(state, messageOpcode, assembled);
        }
    }

    function wsProcessRx(state) {
        while (!state.finalized && !state.failing && state.rxTotal >= 2) {
            const b0 = wsRxPeek(state, 0);
            const b1 = wsRxPeek(state, 1);
            const fin = (b0 & 0x80) !== 0;
            const rsv = (b0 >> 4) & 0x7;
            const opcode = b0 & 0x0f;
            if (rsv !== 0) {
                wsFailConnection(state, 1002);
                return;
            }
            if (opcode !== 0 && opcode !== 1 && opcode !== 2 && opcode !== 8 && opcode !== 9 && opcode !== 10) {
                wsFailConnection(state, 1002);
                return;
            }
            if ((b1 & 0x80) !== 0) {
                wsFailConnection(state, 1002);
                return;
            }
            const lenCode = b1 & 0x7f;
            const isControl = opcode >= 8;
            let headerLen = 2;
            let payloadLen = lenCode;
            if (lenCode === 126) {
                if (state.rxTotal < 4) return;
                payloadLen = (wsRxPeek(state, 2) << 8) | wsRxPeek(state, 3);
                headerLen = 4;
                if (payloadLen < 126) {
                    wsFailConnection(state, 1002);
                    return;
                }
            } else if (lenCode === 127) {
                if (state.rxTotal < 10) return;
                if ((wsRxPeek(state, 2) & 0x80) !== 0) {
                    wsFailConnection(state, 1002);
                    return;
                }
                payloadLen = 0;
                for (let i = 0; i < 8; i++) {
                    payloadLen = payloadLen * 256 + wsRxPeek(state, 2 + i);
                    if (payloadLen > MAX_WS_MESSAGE_BYTES) break;
                }
                headerLen = 10;
                if (payloadLen < 65536) {
                    wsFailConnection(state, 1002);
                    return;
                }
            }
            if (isControl) {
                if (!fin || payloadLen > 125) {
                    wsFailConnection(state, 1002);
                    return;
                }
            } else if (payloadLen > MAX_WS_MESSAGE_BYTES) {
                wsFailConnection(state, 1009);
                return;
            }
            if (state.rxTotal < headerLen + payloadLen) return;
            wsRxAdvance(state, headerLen);
            const payload = wsRxRead(state, payloadLen);
            wsHandleFrame(state, fin, opcode, payload);
        }
    }

    function wsHeaderTokens(values) {
        const tokens = [];
        for (let i = 0; i < values.length; i++) {
            const parts = bootStringSplit(values[i], ",");
            for (let j = 0; j < parts.length; j++) {
                const token = stringToLowerCase(wsTrimOwsText(parts[j]));
                if (token !== "") bootArrayPush(tokens, token);
            }
        }
        return tokens;
    }

    function wsTokenListHas(tokens, wanted) {
        for (let i = 0; i < tokens.length; i++) {
            if (tokens[i] === wanted) return true;
        }
        return false;
    }

    function wsValidateHandshake(state, headerText) {
        const lines = bootStringSplit(headerText, "\r\n");
        if (lines.length === 0) return false;
        const statusParts = bootStringSplit(lines[0], " ");
        if (statusParts.length < 2 || statusParts[0] !== "HTTP/1.1") return false;
        if (statusParts[1] !== "101") return false;
        const headers = new makeMap();
        const mapGetBound = fnCallBind(makeMap.prototype.get);
        const mapSetBound = fnCallBind(makeMap.prototype.set);
        const mapHasBound = fnCallBind(makeMap.prototype.has);
        for (let i = 1; i < lines.length; i++) {
            const line = lines[i];
            if (line === "") continue;
            const colon = stringIndexOf(line, ":");
            if (colon <= 0) return false;
            const rawName = stringSlice(line, 0, colon);
            // RFC 9112 section 5.1: no whitespace is allowed before the
            // colon. The token check below rejects SP/HTAB in `rawName`;
            // field names are never trimmed.
            const name = stringToLowerCase(rawName);
            let value = stringSlice(line, colon + 1);
            let start = 0;
            let end = value.length;
            while (start < end && (value[start] === " " || value[start] === "\t")) start += 1;
            while (end > start && (value[end - 1] === " " || value[end - 1] === "\t")) end -= 1;
            value = stringSlice(value, start, end);
            if (!bootRegExpTest(SUBPROTOCOL_TOKEN_RE, name)) return false;
            const existing = mapGetBound(headers, name);
            if (existing === undefined) {
                mapSetBound(headers, name, [value]);
            } else {
                bootArrayPush(existing, value);
            }
        }
        const upgradeValues = mapGetBound(headers, "upgrade");
        if (!upgradeValues || !wsTokenListHas(wsHeaderTokens(upgradeValues), "websocket")) return false;
        const connectionValues = mapGetBound(headers, "connection");
        if (!connectionValues || !wsTokenListHas(wsHeaderTokens(connectionValues), "upgrade")) return false;
        const acceptValues = mapGetBound(headers, "sec-websocket-accept");
        if (!acceptValues || acceptValues.length !== 1) return false;
        if (acceptValues[0] !== wsAcceptForKey(state.handshakeKey)) return false;
        if (mapHasBound(headers, "sec-websocket-extensions")) return false;
        const protocolValues = mapGetBound(headers, "sec-websocket-protocol");
        if (protocolValues !== undefined) {
            if (protocolValues.length !== 1) return false;
            const chosen = protocolValues[0];
            if (stringIndexOf(chosen, ",") !== -1) return false;
            let found = false;
            for (let i = 0; i < state.protocols.length; i++) {
                if (state.protocols[i] === chosen) found = true;
            }
            if (!found) return false;
            state.protocol = chosen;
        } else if (state.protocols.length > 0) {
            return false;
        }
        return true;
    }

    function wsHandshakeByteAt(state, chunk, hsLen, pos) {
        return pos < hsLen ? state.hsBuf[pos] : chunk[pos - hsLen];
    }

    function wsOnSocketData(state, chunk) {
        if (state.finalized || state.failing || state.deferredFinalizePending) return;
        const view = readViewSlice(chunk);
        if (view === null) return;
        throwIfOutOfBoundsView(view);
        const bytes = copyUint8ArrayExact(view);
        if (!state.handshakeDone) {
            const hsLen = state.hsLen;
            const total = hsLen + bytes.length;
            const scanLimit = total < MAX_HANDSHAKE_BYTES + 4 ? total : MAX_HANDSHAKE_BYTES + 4;
            const scanFrom = hsLen >= 3 ? hsLen - 3 : 0;
            let marker = -1;
            for (let i = scanFrom; i + 3 < scanLimit; i++) {
                if (wsHandshakeByteAt(state, bytes, hsLen, i) === 13
                    && wsHandshakeByteAt(state, bytes, hsLen, i + 1) === 10
                    && wsHandshakeByteAt(state, bytes, hsLen, i + 2) === 13
                    && wsHandshakeByteAt(state, bytes, hsLen, i + 3) === 10) {
                    marker = i;
                    break;
                }
            }
            if (marker === -1) {
                if (total > MAX_HANDSHAKE_BYTES + 4) {
                    wsFailConnection(state, null);
                    return;
                }
                if (bytes.length > 0) {
                    typedArraySet(state.hsBuf, bytes, hsLen);
                    state.hsLen = total;
                }
                return;
            }
            if (marker > MAX_HANDSHAKE_BYTES) {
                wsFailConnection(state, null);
                return;
            }
            // Copy only the header portion of this chunk into the fixed
            // staging buffer; pipelined bytes after the terminator go
            // straight to the coalesced receive queue.
            if (marker > hsLen) {
                typedArraySet(state.hsBuf, uint8ViewSlice(bytes, 0, marker - hsLen), hsLen);
            }
            state.handshakeDone = true;
            state.hsLen = marker;
            wsClearTimer(state, "handshake");
            const headerBytes = uint8ViewSlice(state.hsBuf, 0, marker);
            // Strict byte-level validation: no CTLs (other than HTAB in
            // field values and CRLF line separators) and no DEL.
            let headerBytesOk = true;
            for (let i = 0; i < headerBytes.length; i++) {
                const b = headerBytes[i];
                if (b === 0x7f || (b < 0x20 && b !== 0x09 && b !== 0x0d && b !== 0x0a)) {
                    headerBytesOk = false;
                    break;
                }
                if (b === 0x0d && (i + 1 >= headerBytes.length || headerBytes[i + 1] !== 0x0a)) {
                    headerBytesOk = false;
                    break;
                }
                if (b === 0x0a && (i === 0 || headerBytes[i - 1] !== 0x0d)) {
                    headerBytesOk = false;
                    break;
                }
            }
            let headerText = "";
            if (headerBytesOk) {
                for (let i = 0; i < headerBytes.length; i++) {
                    headerText += stringFromCharCode(headerBytes[i]);
                }
            }
            // `leftoverStart >= 1` is invariant: the marker search
            // starts at `max(0, hsLen - 3)`, so `marker + 4 - hsLen`
            // cannot be negative and the terminator's tail in this
            // chunk is all of the leftover there is.
            const leftoverStart = marker + 4 - hsLen;
            let leftover = null;
            if (leftoverStart < bytes.length) {
                leftover = uint8ViewSlice(bytes, leftoverStart, bytes.length);
            }
            state.hsBuf = null;
            state.hsLen = 0;
            if (!headerBytesOk || !wsValidateHandshake(state, headerText)) {
                wsFailConnection(state, null);
                return;
            }
            state.readyState = 1;
            state.wasOpen = true;
            if (leftover !== null && leftover.length > 0) {
                wsRxAppend(state, leftover);
            }
            if (bootEventCtor !== null) {
                wsFireEvent(state, new bootEventCtor("open"));
            }
            wsProcessRx(state);
            return;
        }
        wsRxAppend(state, bytes);
        wsProcessRx(state);
    }

    function wsBuildHandshakeRequest(state) {
        let request = "GET " + state.target + " HTTP/1.1\r\n"
            + "Host: " + state.hostHeader + "\r\n"
            + "Upgrade: websocket\r\n"
            + "Connection: Upgrade\r\n"
            + "Sec-WebSocket-Key: " + state.handshakeKey + "\r\n"
            + "Sec-WebSocket-Version: 13\r\n";
        if (state.protocols.length > 0) {
            request += "Sec-WebSocket-Protocol: " + bootArrayJoin(state.protocols, ", ") + "\r\n";
        }
        request += "\r\n";
        return encodeStringToBytes(request, "utf8");
    }

    function wsStartConnection(state) {
        const failAsync = () => {
            scheduleMicrotask(() => wsFailConnection(state, null));
        };
        let netMod = cachedNetMod;
        if (netMod === null) {
            netMod = resolveWebSocketBuiltin("node:net");
            if (netMod) {
                cachedNetMod = netMod;
                wsCaptureNetMethods(netMod);
                if (bootNetConnect === null && typeof netMod.connect !== "function") netMod = null;
            } else {
                netMod = null;
            }
        }
        if (netMod === null) {
            failAsync();
            return;
        }
        let tlsMod = null;
        if (state.secure) {
            tlsMod = cachedTlsMod;
            if (tlsMod === null) {
                tlsMod = resolveWebSocketBuiltin("node:tls");
                if (tlsMod) {
                    cachedTlsMod = tlsMod;
                    wsCaptureTlsMethods(tlsMod);
                    if (bootTlsConnect === null && typeof tlsMod.connect !== "function") tlsMod = null;
                } else {
                    tlsMod = null;
                }
            }
            if (tlsMod === null) {
                failAsync();
                return;
            }
        }
        let socket;
        try {
            const options = { port: state.port, host: state.hostname };
            if (state.secure) {
                socket = bootTlsConnect !== null
                    ? reflectApplyIntrinsic(bootTlsConnect, undefined, [options])
                    : tlsMod.connect(options);
            } else {
                socket = bootNetConnect !== null
                    ? reflectApplyIntrinsic(bootNetConnect, undefined, [options])
                    : netMod.connect(options);
            }
        } catch (_ignored) {
            failAsync();
            return;
        }
        if (socket === null || socket === undefined || bootEeOn === null) {
            failAsync();
            return;
        }
        state.socket = socket;
        let socketConnected = false;
        const onConnected = () => {
            if (socketConnected || state.finalized || state.failing || state.deferredFinalizePending) return;
            socketConnected = true;
            if (state.readyState !== 0) return;
            try {
                wsWriteFrame(state, wsBuildHandshakeRequest(state), () => {});
            } catch (_ignored) {
                wsFailConnection(state, null);
            }
        };
        try {
            wsSocketOn(state, socket, "data", (chunk) => wsOnSocketData(state, chunk));
            wsSocketOn(state, socket, "error", () => wsOnSocketGone(state));
            wsSocketOn(state, socket, "close", () => wsOnSocketGone(state));
            wsSocketOn(state, socket, "end", () => wsOnSocketGone(state));
            if (state.secure) {
                wsSocketOn(state, socket, "secureConnect", onConnected);
                wsSocketOn(state, socket, "connect", onConnected);
            } else {
                wsSocketOn(state, socket, "connect", onConnected);
            }
        } catch (_ignored) {
            wsDestroySocket(state);
            failAsync();
            return;
        }
        let armed = false;
        try {
            armed = wsArmTimer(state, "handshake", () => wsFailConnection(state, null), HANDSHAKE_TIMEOUT_MS);
        } catch (_ignored) {
            armed = false;
        }
        if (!armed) {
            wsDestroySocket(state);
            wsFailConnection(state, null);
        }
    }

    function wsSnapshotSendData(data) {
        if (typeof data === "string") {
            const byteLen = wsUtf8ByteLength(data, MAX_WS_MESSAGE_BYTES);
            if (byteLen > MAX_WS_MESSAGE_BYTES) {
                throw new makeRangeError("WebSocket send data exceeds the maximum message size");
            }
            return { bytes: encodeStringToBytes(data, "utf8"), blob: null, opcode: 1, byteLen };
        }
        if (data !== null && typeof data === "object") {
            const blobState = getBlobStateRaw(data);
            if (blobState !== undefined) {
                if (blobState.size > MAX_WS_MESSAGE_BYTES) {
                    throw new makeRangeError("WebSocket send data exceeds the maximum message size");
                }
                return { bytes: null, blob: data, opcode: 2, byteLen: blobState.size };
            }
            if (isSharedArrayBuffer(data)) {
                throw new makeTypeError("WebSocket send data must not be a SharedArrayBuffer");
            }
            let isArrayBuffer = false;
            let arrayBufferLen = 0;
            try {
                arrayBufferLen = abByteLengthOf(data);
                isArrayBuffer = true;
            } catch (_ignored) {}
            if (isArrayBuffer) {
                if (isDetachedBuffer(data)) {
                    throw new makeTypeError("WebSocket send data must not be a detached ArrayBuffer");
                }
                if (arrayBufferLen > MAX_WS_MESSAGE_BYTES) {
                    throw new makeRangeError("WebSocket send data exceeds the maximum message size");
                }
                return { bytes: copyUint8ArrayExact(new makeUint8Array(data)), blob: null, opcode: 2, byteLen: arrayBufferLen };
            }
            // Detached views must be rejected BEFORE `readViewSlice`,
            // which degrades detached views to a fresh empty view whose
            // buffer is not the detached one.
            let detachedView = false;
            let viewTag;
            try {
                viewTag = taTagOf(data);
            } catch (_ignored) {
                viewTag = undefined;
            }
            if (viewTag !== undefined) {
                try {
                    detachedView = isDetachedBuffer(taBufferOf(data));
                } catch (_ignored) {
                    detachedView = false;
                }
            } else {
                try {
                    detachedView = isDetachedBuffer(dvBufferOf(data));
                } catch (_ignored) {
                    detachedView = false;
                }
            }
            if (detachedView) {
                throw new makeTypeError("WebSocket send data must not be a detached view");
            }
            throwIfOutOfBoundsView(data);
            const view = readViewSlice(data);
            if (view !== null) {
                const buf = taBufferOf(view);
                if (isSharedArrayBuffer(buf)) {
                    throw new makeTypeError("WebSocket send data must not be backed by a SharedArrayBuffer");
                }
                const byteLen = taByteLengthOf(view);
                if (byteLen > MAX_WS_MESSAGE_BYTES) {
                    throw new makeRangeError("WebSocket send data exceeds the maximum message size");
                }
                return { bytes: copyUint8ArrayExact(view), blob: null, opcode: 2, byteLen };
            }
            throw new makeTypeError("WebSocket send parameter must be a string, Blob, ArrayBuffer, or ArrayBufferView");
        }
        if (typeof data === "symbol") {
            throw new makeTypeError("WebSocket send parameter must be a string, Blob, ArrayBuffer, or ArrayBufferView");
        }
        const text = stringCoerce(data);
        const byteLen = wsUtf8ByteLength(text, MAX_WS_MESSAGE_BYTES);
        if (byteLen > MAX_WS_MESSAGE_BYTES) {
            throw new makeRangeError("WebSocket send data exceeds the maximum message size");
        }
        return { bytes: encodeStringToBytes(text, "utf8"), blob: null, opcode: 1, byteLen };
    }

    function wsSendTaskAllowed(state) {
        if (state.finalized || state.failing || state.socket === null) return false;
        if (!(state.readyState === 1 || (state.readyState === 2 && state.closeQueued))) return false;
        if (!state.peerCloseReceived) return true;
        // Drain exception: the peer's Close arrived while our own
        // Close was still queued behind these pre-close sends. Those
        // sends (enqueued before `close()`) still drain ahead of the
        // client's Close frame; sends issued after `close()` are
        // never enqueued, so none slip in here.
        return state.peerCloseDeferred !== null && !state.clientCloseSent;
    }

    function wsEnqueueSend(state, snapshot) {
        const byteLen = snapshot.byteLen;
        state.sendQueueCount += 1;
        let counted = true;
        const settleCount = () => {
            if (counted) {
                counted = false;
                if (state.sendQueueCount > 0) state.sendQueueCount -= 1;
            }
        };
        const task = () => {
            if (!wsSendTaskAllowed(state)) {
                state.bufferedAmount = mathMax(0, state.bufferedAmount - byteLen);
                settleCount();
                return undefined;
            }
            const writeIt = (payload) => new bootProtos.NativePromise((resolve) => {
                let settled = false;
                const done = () => {
                    if (settled) return;
                    settled = true;
                    state.bufferedAmount = mathMax(0, state.bufferedAmount - byteLen);
                    settleCount();
                    resolve();
                };
                // A lost message must fail the connection (error +
                // close(1006, wasClean: false)), never leave it OPEN
                // after silently discarding the send.
                const failSend = () => {
                    done();
                    wsFailConnection(state, null);
                };
                let frame = null;
                try {
                    frame = wsEncodeFrame(true, snapshot.opcode, payload);
                } catch (_ignored) {
                    failSend();
                    return;
                }
                if (state.socket === null) {
                    failSend();
                    return;
                }
                if (wsSocketWriteBound(state) === null) {
                    failSend();
                    return;
                }
                // `wsWriteFrameResult` covers a synchronous throw from
                // the boot-captured socket write and reports a truthy
                // write-callback `err` as `ok === false`.
                wsWriteFrameResult(state, frame, (ok) => {
                    if (ok) {
                        done();
                    } else {
                        failSend();
                    }
                });
            });
            if (snapshot.blob !== null) {
                return bootPromiseThen(blobArrayBufferBound(snapshot.blob), (buffer) => {
                    if (!wsSendTaskAllowed(state)) {
                        state.bufferedAmount = mathMax(0, state.bufferedAmount - byteLen);
                        settleCount();
                        return undefined;
                    }
                    let payload;
                    try {
                        payload = new makeUint8Array(buffer);
                    } catch (_ignored) {
                        state.bufferedAmount = mathMax(0, state.bufferedAmount - byteLen);
                        settleCount();
                        return undefined;
                    }
                    return writeIt(payload);
                }, () => {
                    state.bufferedAmount = mathMax(0, state.bufferedAmount - byteLen);
                    settleCount();
                });
            }
            return writeIt(snapshot.bytes);
        };
        state.sendChain = bootPromiseThen(state.sendChain, task, task);
        state.sendChain = bootPromiseThen(state.sendChain, () => undefined, () => undefined);
    }

    // Web IDL `[Clamp] unsigned short` conversion: NaN -> 0, values at or
    // below 0 -> 0, values at or above 65535 -> 65535, otherwise round
    // half to even. Symbol/BigInt inputs throw `TypeError` (via the
    // explicit check and via `+value` itself).
    function wsToUint16Clamp(value) {
        if (typeof value === "symbol" || typeof value === "bigint") {
            throw new makeTypeError("WebSocket.close code must be a number");
        }
        const n = +value;
        if (n !== n) return 0;
        if (n <= 0) return 0;
        if (n >= 65535) return 65535;
        const lower = bootMathFloor(n);
        const diff = n - lower;
        if (diff > 0.5) return lower + 1;
        if (diff < 0.5) return lower;
        return lower % 2 === 0 ? lower : lower + 1;
    }

    function bindWebSocketGlobals(boot) {
        if (WebSocketCtor !== null) return WebSocketCtor;
        if (boot === null || boot === undefined || typeof boot.EventTarget !== "function") {
            return undefined;
        }
        const BootEventTarget = boot.EventTarget;
        bootEventCtor = typeof boot.Event === "function" ? boot.Event : null;
        bootMessageEventCtor = typeof boot.MessageEvent === "function" ? boot.MessageEvent : null;
        bootCloseEventCtor = typeof boot.CloseEvent === "function" ? boot.CloseEvent : null;
        bootErrorEventCtor = typeof boot.ErrorEvent === "function" ? boot.ErrorEvent : null;
        bootDomExceptionCtor = typeof boot.DOMException === "function" ? boot.DOMException : null;
        const dispatchDesc = getOwnPropertyDescriptor(BootEventTarget.prototype, "dispatchEvent");
        bootDispatchEvent = dispatchDesc && typeof dispatchDesc.get === "function"
            ? null
            : fnCallBind(BootEventTarget.prototype.dispatchEvent);
        if (typeof BootEventTarget.prototype.addEventListener === "function") {
            bootAddEventListener = fnCallBind(BootEventTarget.prototype.addEventListener);
        }
        if (typeof BootEventTarget.prototype.removeEventListener === "function") {
            bootRemoveEventListener = fnCallBind(BootEventTarget.prototype.removeEventListener);
        }
        // Capture the internal socket surface now, while the bind runs
        // during web-globals installation before any user code can
        // replace `Socket.prototype` methods or module `connect`
        // functions. Blocked modules simply leave the captures null and
        // connections fail closed later.
        try {
            const bootNetModule = resolveWebSocketBuiltin("node:net");
            if (bootNetModule) {
                cachedNetMod = bootNetModule;
                wsCaptureNetMethods(bootNetModule);
            }
        } catch (_ignored) {}
        try {
            const bootTlsModule = resolveWebSocketBuiltin("node:tls");
            if (bootTlsModule) {
                cachedTlsMod = bootTlsModule;
                wsCaptureTlsMethods(bootTlsModule);
            }
        } catch (_ignored) {}

        class WebSocket extends BootEventTarget {
            constructor(url, protocols) {
                if (new.target === undefined) {
                    throw new makeTypeError("WebSocket constructor requires 'new'");
                }
                super();
                const parsedUrl = wsParseUrl(url);
                const protocolList = wsParseProtocols(protocols);
                if (activeWebSockets >= MAX_OPEN_WEBSOCKETS) {
                    throw wsDomException("Failed to construct 'WebSocket': too many open WebSocket connections.", "InvalidStateError");
                }
                const state = {
                    brand: kWebSocketBrand,
                    self: this,
                    url: parsedUrl.canonical,
                    origin: parsedUrl.origin,
                    secure: parsedUrl.secure,
                    hostHeader: parsedUrl.hostHeader,
                    hostname: parsedUrl.hostname,
                    port: parsedUrl.port,
                    target: parsedUrl.target,
                    protocols: protocolList,
                    protocol: "",
                    readyState: 0,
                    binaryType: "blob",
                    bufferedAmount: 0,
                    socket: null,
                    finalized: false,
                    failing: false,
                    wasOpen: false,
                    handshakeDone: false,
                    handshakeKey: wsBase64(wsRandomBytes(16)),
                    hsBuf: new makeUint8Array(MAX_HANDSHAKE_BYTES + 4),
                    hsLen: 0,
                    rxSlabs: [],
                    rxHead: 0,
                    rxHeadOff: 0,
                    rxTotal: 0,
                    frag: null,
                    controlPending: 0,
                    peerCloseReceived: false,
                    pendingPeerClose: null,
                    peerCloseEchoDone: false,
                    peerCloseEchoOk: false,
                    peerCloseDeferred: null,
                    closeQueued: false,
                    clientCloseSent: false,
                    deferredFinalizePending: false,
                    sendQueueCount: 0,
                    timers: { handshake: null, close: null },
                    sendChain: bootPromiseResolve(),
                    handlers: {
                        open: { fn: null, wrapper: null },
                        message: { fn: null, wrapper: null },
                        error: { fn: null, wrapper: null },
                        close: { fn: null, wrapper: null },
                    },
                };
                weakMapSet(kWebSocketState, this, state);
                activeWebSockets += 1;
                wsStartConnection(state);
            }

            get url() {
                return wsRequireState(this).url;
            }

            get readyState() {
                return wsRequireState(this).readyState;
            }

            get bufferedAmount() {
                return wsRequireState(this).bufferedAmount;
            }

            get extensions() {
                wsRequireState(this);
                return "";
            }

            get protocol() {
                return wsRequireState(this).protocol;
            }

            get binaryType() {
                return wsRequireState(this).binaryType;
            }

            set binaryType(value) {
                const state = wsRequireState(this);
                if (value === "blob" || value === "arraybuffer") {
                    state.binaryType = value;
                }
            }

            get onopen() {
                return wsGetEventHandler(wsRequireState(this), "open");
            }

            set onopen(listener) {
                wsSetEventHandler(wsRequireState(this), "open", "open", listener);
            }

            get onmessage() {
                return wsGetEventHandler(wsRequireState(this), "message");
            }

            set onmessage(listener) {
                wsSetEventHandler(wsRequireState(this), "message", "message", listener);
            }

            get onerror() {
                return wsGetEventHandler(wsRequireState(this), "error");
            }

            set onerror(listener) {
                wsSetEventHandler(wsRequireState(this), "error", "error", listener);
            }

            get onclose() {
                return wsGetEventHandler(wsRequireState(this), "close");
            }

            set onclose(listener) {
                wsSetEventHandler(wsRequireState(this), "close", "close", listener);
            }

            send(data) {
                const state = wsRequireState(this);
                if (arguments.length < 1) {
                    throw new makeTypeError("WebSocket.send requires at least 1 argument");
                }
                if (state.readyState === 0) {
                    throw wsDomException("WebSocket is not open: still in the CONNECTING state.", "InvalidStateError");
                }
                const snapshot = wsSnapshotSendData(data);
                if (state.readyState === 2 || state.readyState === 3) {
                    state.bufferedAmount += snapshot.byteLen;
                    return;
                }
                if (state.bufferedAmount + snapshot.byteLen > MAX_WS_BUFFERED_BYTES) {
                    throw new makeRangeError("WebSocket bufferedAmount exceeds the maximum queued size");
                }
                if (state.sendQueueCount >= MAX_SEND_QUEUE) {
                    throw new makeRangeError("WebSocket send queue exceeds the maximum queued messages");
                }
                state.bufferedAmount += snapshot.byteLen;
                wsEnqueueSend(state, snapshot);
            }

            close(code, reason) {
                const state = wsRequireState(this);
                let closeCode = 1005;
                if (code !== undefined) {
                    closeCode = wsToUint16Clamp(code);
                    if (closeCode !== 1000 && (closeCode < 3000 || closeCode > 4999)) {
                        throw wsDomException(
                            "Failed to execute 'close' on 'WebSocket': The code must be either 1000, or between 3000 and 4999.",
                            "InvalidAccessError",
                        );
                    }
                }
                let reasonBytes = new makeUint8Array(0);
                if (reason !== undefined) {
                    if (typeof reason === "symbol") {
                        throw new makeTypeError("WebSocket.close reason must be a string");
                    }
                    const reasonText = stringCoerce(reason);
                    if (wsUtf8ByteLength(reasonText, 123) > 123) {
                        throw wsDomException("Failed to execute 'close' on 'WebSocket': The reason must not exceed 123 bytes.", "SyntaxError");
                    }
                    reasonBytes = encodeStringToBytes(reasonText, "utf8");
                }
                if (state.readyState === 2 || state.readyState === 3) {
                    return;
                }
                if (state.readyState === 0) {
                    // WHATWG section 4: closing while CONNECTING moves to
                    // CLOSING synchronously, destroys the transport, and
                    // queues finalization as a task so listeners installed
                    // immediately after `close()` still receive `error`
                    // and `close`.
                    state.readyState = 2;
                    state.deferredFinalizePending = true;
                    wsClearTimer(state, "handshake");
                    wsClearTimer(state, "close");
                    wsDestroySocket(state);
                    const fireDeferred = () => {
                        if (state.finalized) return;
                        state.deferredFinalizePending = false;
                        wsDestroySocket(state);
                        wsFinalize(state, false, 1006, "", true);
                    };
                    let scheduled = false;
                    try {
                        if (bootTimerSetTimeout !== null) {
                            const deferredId = bootTimerSetTimeout(fireDeferred, 0);
                            wsUnrefTimer(deferredId);
                            scheduled = true;
                        } else if (timersMod !== null && typeof timersMod.setTimeout === "function") {
                            const deferredId = timersMod.setTimeout(fireDeferred, 0);
                            wsUnrefTimer(deferredId);
                            scheduled = true;
                        }
                    } catch (_ignored) {
                        scheduled = false;
                    }
                    if (!scheduled) {
                        try {
                            scheduleMicrotask(fireDeferred);
                        } catch (_ignored) {
                            fireDeferred();
                        }
                    }
                    return;
                }
                state.readyState = 2;
                state.closeQueued = true;
                let payload;
                if (code === undefined) {
                    payload = new makeUint8Array(0);
                } else {
                    payload = new makeUint8Array(2 + reasonBytes.length);
                    payload[0] = (closeCode >> 8) & 0xff;
                    payload[1] = closeCode & 0xff;
                    typedArraySet(payload, reasonBytes, 2);
                }
                let frame = null;
                try {
                    frame = wsEncodeFrame(true, 0x8, payload);
                } catch (_ignored) {
                    wsFailConnection(state, null);
                    return;
                }
                // Queue the Close frame BEHIND every previously enqueued
                // send so frames reach the peer in FIFO order. Sends
                // issued after `close()` hit the CLOSING branch in
                // `send()` and are never enqueued behind it.
                const closeTask = () => {
                    if (state.finalized || state.socket === null) {
                        return undefined;
                    }
                    // If the peer's Close already arrived and was not
                    // deferred behind this queued Close (e.g. a
                    // server-initiated close being echoed separately),
                    // there is nothing left for this task to write.
                    // The deferred case DOES write: it is the client's
                    // Close frame (its reply to the peer's Close).
                    if (state.peerCloseReceived && state.peerCloseDeferred === null) {
                        return undefined;
                    }
                    return new bootProtos.NativePromise((resolve) => {
                        wsWriteFrameResult(state, frame, (ok) => {
                            // `clientCloseSent` is set ONLY here, once
                            // the Close frame has actually been written
                            // successfully via the socket write -- never
                            // when `close()` merely queued it.
                            if (ok) state.clientCloseSent = true;
                            resolve();
                            if (!ok) {
                                if (!state.finalized) {
                                    wsFailConnection(state, null);
                                }
                                return;
                            }
                            if (state.finalized) return;
                            const deferred = state.peerCloseDeferred;
                            if (deferred !== null) {
                                // Both endpoints have now sent and
                                // received a Close frame (queued sends
                                // drained ahead of ours): finalize
                                // cleanly with the peer's code/reason.
                                state.peerCloseDeferred = null;
                                wsClearAllTimers(state);
                                wsDestroySocket(state);
                                wsFinalize(state, true, deferred.code, deferred.reason, false);
                            }
                        });
                    });
                };
                state.sendChain = bootPromiseThen(state.sendChain, closeTask, closeTask);
                state.sendChain = bootPromiseThen(state.sendChain, () => undefined, () => undefined);
                let armed = false;
                try {
                    armed = wsArmTimer(state, "close", () => wsFailConnection(state, null), CLOSE_TIMEOUT_MS);
                } catch (_ignored) {
                    armed = false;
                }
                if (!armed) {
                    wsFailConnection(state, null);
                }
            }

            get [Symbol.toStringTag]() {
                return "WebSocket";
            }
        }

        const constants = [
            ["CONNECTING", 0],
            ["OPEN", 1],
            ["CLOSING", 2],
            ["CLOSED", 3],
        ];
        for (let i = 0; i < constants.length; i++) {
            const desc = {
                __proto__: null,
                value: constants[i][1],
                writable: false,
                enumerable: true,
                configurable: false,
            };
            bootDefineProperty(WebSocket, constants[i][0], desc);
            bootDefineProperty(WebSocket.prototype, constants[i][0], desc);
        }
        WebSocketCtor = WebSocket;
        return WebSocketCtor;
    }

    return objectFreeze({
        bindWebSocket: bindWebSocketGlobals,
    });
    })();
