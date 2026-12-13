    // -------------------------------------------------------------------------
    // node:quic (Transport-only Phase 1, V8 + Lite, native only)
    //
    // The host owns the sans-I/O QUIC engine, UDP socket, and timers. This
    // facade owns option validation, the event pump, EventEmitter semantics,
    // stream ordering, and ref/unref accounting. HTTP/3 and QPACK are Phase 2
    // and throw ERR_NOT_IMPLEMENTED.
    // -------------------------------------------------------------------------
    let quicMod = null;

    if (typeof host.quicConnect === "function") {
        const QUIC_CC = objectFreeze({
            __proto__: null,
            RENO: "reno",
            CUBIC: "cubic",
            BBR: "bbr",
        });
        const QUIC_CONSTANTS = objectFreeze({
            __proto__: null,
            cc: QUIC_CC,
            DEFAULT_CIPHERS: "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256",
            DEFAULT_GROUPS: "X25519:P-256:P-384",
        });
        const MAX_STREAM_BUFFER = 16 * 1024 * 1024;
        const HIGH_WATER = 1024 * 1024;
        const MAX_UDP_PAYLOAD = 65507;
        const endpoints = new Set();
        const jsonParse = JSON.parse;
        const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
        const symbolAsyncDispose = typeof Symbol.asyncDispose === "symbol"
            ? Symbol.asyncDispose
            : Symbol.for("nodejs.asyncDispose");
        const symbolAsyncIterator = Symbol.asyncIterator;

        const quicError = (code, message, ctor) => makeNodeError(ctor || makeError, code, message);
        const argType = (name, value) => quicError(
            "ERR_INVALID_ARG_TYPE",
            `The "${name}" argument has an invalid type.${formatArgTypeReceived(value)}`,
            makeTypeError,
        );
        const notImplemented = (name) => quicError(
            "ERR_NOT_IMPLEMENTED",
            `${name} is not implemented by the Phase 1 transport-only node:quic surface`,
        );
        const closedError = () => quicError("ERR_QUIC_CLOSED", "QUIC session or endpoint is closed");

        function normalizeAlpn(value) {
            if (value === undefined) return undefined;
            if (typeof value === "string") {
                if (value.length === 0 || value.length > 255) {
                    throw quicError("ERR_INVALID_ARG_VALUE", "alpn identifiers must be 1 to 255 bytes");
                }
                return value;
            }
            if (!arrayIsArray(value)) throw argType("alpn", value);
            if (value.length === 0 || value.length > 16) {
                throw quicError("ERR_INVALID_ARG_VALUE", "alpn must contain between 1 and 16 identifiers");
            }
            const out = [];
            for (let index = 0; index < value.length; index++) {
                const item = ownOpt(value, index);
                if (typeof item !== "string" || item.length === 0 || item.length > 255) {
                    throw quicError("ERR_INVALID_ARG_VALUE", "alpn identifiers must be 1 to 255 bytes");
                }
                defineDataProp(out, index, item);
            }
            return out;
        }

        // Converts a Buffer/TypedArray/DataView/ArrayBuffer to base64 without
        // consulting guest-mutable prototype methods.
        function bytesToBase64(view, name) {
            if (typeof view === "string") {
                const bytes = host.bufferDecode(view, "utf8");
                return host.bufferEncode(bytes, "base64");
            }
            if (view === null || view === undefined || typeof view !== "object") {
                throw argType(name, view);
            }
            let buffer;
            let offset = 0;
            let length;
            try {
                const tag = taTagOf(view);
                if (tag !== undefined) {
                    buffer = taBufferOf(view);
                    offset = taByteOffsetOf(view);
                    length = taByteLengthOf(view);
                } else if (view instanceof makeArrayBuffer) {
                    buffer = view;
                    length = abByteLengthOf(view);
                } else {
                    buffer = dvBufferOf(view);
                    offset = dvByteOffsetOf(view);
                    length = dvByteLengthOf(view);
                }
            } catch {
                throw argType(name, view);
            }
            if (isSharedArrayBuffer(buffer)) throw argType(name, view);
            return host.bufferEncode(makeUint8Array(buffer, offset, length), "base64");
        }

        function materialList(value, name) {
            if (value === undefined || value === null) return undefined;
            if (arrayIsArray(value)) {
                const out = [];
                for (let index = 0; index < value.length; index++) {
                    defineDataProp(out, index, bytesToBase64(ownOpt(value, index), `${name}[${index}]`));
                }
                return out;
            }
            return [bytesToBase64(value, name)];
        }

        function checkInt(name, value, min, max) {
            if (value === undefined) return undefined;
            if (!numberIsInteger(value) || value < min || value > max) {
                throw quicError(
                    "ERR_INVALID_ARG_VALUE",
                    `${name} must be an integer between ${min} and ${max}`,
                    makeRangeError,
                );
            }
            return value;
        }

        function normalizeOptions(options, forServer) {
            if (options === undefined || options === null) options = { __proto__: null };
            if (typeof options !== "object") throw argType("options", options);
            const out = { __proto__: null };
            const address = ownOpt(options, "address");
            if (address !== undefined) {
                if (typeof address !== "string" || address.length === 0 || address.length > 255) {
                    throw argType("options.address", address);
                }
                out.address = address;
            }
            const alpn = normalizeAlpn(ownOpt(options, "alpn"));
            if (alpn !== undefined) out.alpn = alpn;
            const certs = materialList(ownOpt(options, "certs"), "options.certs");
            if (certs !== undefined) out.certs = certs;
            const keys = materialList(ownOpt(options, "keys"), "options.keys");
            if (keys !== undefined) out.keys = keys;
            const ca = materialList(ownOpt(options, "ca"), "options.ca");
            if (ca !== undefined) out.ca = ca;
            const servername = ownOpt(options, "servername");
            if (servername !== undefined) {
                if (typeof servername !== "string" || servername.length === 0 || servername.length > 255) {
                    throw argType("options.servername", servername);
                }
                out.servername = servername;
            }
            const reject = ownOpt(options, "rejectUnauthorized");
            if (reject !== undefined) {
                if (typeof reject !== "boolean") throw argType("options.rejectUnauthorized", reject);
                out.rejectUnauthorized = reject;
            } else if (forServer === false) {
                out.rejectUnauthorized = true;
            }
            const cc = ownOpt(options, "cc");
            if (cc !== undefined) {
                if (typeof cc !== "string") throw argType("options.cc", cc);
                const normalized = stringToLowerCase(cc);
                if (normalized !== "reno" && normalized !== "cubic" && normalized !== "bbr") {
                    throw quicError("ERR_INVALID_ARG_VALUE", "cc must be 'reno', 'cubic', or 'bbr'");
                }
                out.cc = normalized;
            }
            out.maxIdleTimeout = checkInt(
                "options.maxIdleTimeout",
                ownOpt(options, "maxIdleTimeout"),
                1,
                86_400_000,
            );
            out.maxStreamsBidi = checkInt(
                "options.maxStreamsBidi",
                ownOpt(options, "maxStreamsBidi"),
                1,
                256,
            );
            out.maxStreamsUni = checkInt(
                "options.maxStreamsUni",
                ownOpt(options, "maxStreamsUni"),
                1,
                256,
            );
            out.handshakeTimeout = checkInt(
                "options.handshakeTimeout",
                ownOpt(options, "handshakeTimeout"),
                1,
                300_000,
            );
            if (ownOpt(options, "qlog") === true) throw notImplemented("qlog");
            if (ownOpt(options, "enableEarlyData") === true) throw notImplemented("enableEarlyData");
            return out;
        }

        function optionsJson(options) {
            return JSON.stringify(options);
        }

        function invoke(name, ...args) {
            const result = host[name](...args);
            if (result !== null && typeof result === "object"
                && typeof result.then !== "function") {
                const promise = ownOpt(result, 0);
                if (promise !== undefined && typeof promise.then === "function") {
                    return { promise, token: ownOpt(result, 1) };
                }
            }
            return { promise: result, token: null };
        }

        function statsSnapshot(value) {
            const out = { __proto__: null };
            const keys = objectKeys(value);
            for (let index = 0; index < keys.length; index++) {
                const key = keys[index];
                const item = ownOpt(value, key);
                out[key] = typeof item === "number" ? BigInt(item) : item;
            }
            return objectFreeze(out);
        }

        function parseResult(value) {
            if (value === null || value === undefined) return null;
            return typeof value === "string" ? jsonParse(value) : value;
        }

        function applyRef(pending, refed) {
            if (pending.token !== null && typeof host.quicSetRef === "function") {
                host.quicSetRef(pending.token, refed);
                return;
            }
            if (refed) {
                if (typeof host.refOpPromise === "function") host.refOpPromise(pending.promise);
            } else if (typeof host.unrefOpPromise === "function") {
                host.unrefOpPromise(pending.promise);
            }
        }

        class QuicError extends makeError {
            constructor(message, options) {
                super(message);
                this.name = "QuicError";
                const opts = options !== null && typeof options === "object" ? options : {};
                this.code = typeof ownOpt(opts, "code") === "string" ? ownOpt(opts, "code") : "ERR_QUIC";
                this.errno = this.code;
                this.errorCode = ownOpt(opts, "errorCode") ?? 0;
                this.remote = ownOpt(opts, "remote") === true;
            }
        }

        class QuicEndpoint extends EventEmitter {
            #id = null;
            #address = null;
            #options;
            #refed = true;
            #closed = false;
            #destroyed = false;
            #pumping = false;
            #pending = new Set();
            #sessions = new Map();
            #onsession = null;
            #keepAlive = null;
            #stats = objectFreeze({
                __proto__: null,
                bytesSent: 0n,
                bytesReceived: 0n,
                packetsSent: 0n,
                packetsReceived: 0n,
                clientSessions: 0n,
                serverSessions: 0n,
                activeSessions: 0n,
            });

            constructor(options) {
                super();
                this.#options = normalizeOptions(options, null);
            }

            get address() { return this.#address; }
            get closed() { return this.#closed; }
            get closing() { return this.#closed && !this.#destroyed; }
            get destroyed() { return this.#destroyed; }
            get busy() { return false; }
            get stats() { return this.#stats; }

            get [Symbol.toStringTag]() { return "QuicEndpoint"; }

            _id() { return this.#id; }
            _keepAliveActive() { return this.#keepAlive !== null && this.#keepAlive.hasRef(); }

            async _sessionStats(sessionId) {
                if (this.#id === null) return null;
                return parseResult(await this._track(invoke("quicStats", this.#id, sessionId)));
            }

            _track(pending) {
                if (pending.promise === null || typeof pending.promise !== "object"
                    || typeof pending.promise.then !== "function") {
                    return bootPromiseResolve(pending.promise);
                }
                const entry = { pending, refed: this.#refed };
                this.#pending.add(entry);
                applyRef(pending, entry.refed);
                bootPromiseThen(pending.promise,
                    () => { this.#pending.delete(entry); },
                    () => { this.#pending.delete(entry); });
                return pending.promise;
            }

            #mergeOptions(options, forServer) {
                if (options === undefined || options === null) return this.#options;
                const override = normalizeOptions(options, forServer);
                const merged = { __proto__: null };
                for (const source of [this.#options, override]) {
                    const keys = objectKeys(source);
                    for (let index = 0; index < keys.length; index++) {
                        const key = keys[index];
                        if (ownOpt(source, key) !== undefined) merged[key] = ownOpt(source, key);
                    }
                }
                return merged;
            }

            async #ensureId(options, listen) {
                if (this.#id !== null) return this.#id;
                const merged = this.#mergeOptions(options, listen);
                const info = parseResult(await this._track(invoke("quicListen", optionsJson(merged))));
                if (info === null || typeof info.id !== "number") throw closedError();
                this.#id = info.id;
                this.#address = info.address;
                endpoints.add(this);
                return this.#id;
            }

            async listen(onsession, options) {
                if (typeof onsession !== "function") throw argType("onsession", onsession);
                if (this.#closed) throw closedError();
                this.#onsession = onsession;
                if (this.#id !== null) {
                    const merged = this.#mergeOptions(options, true);
                    await this._track(invoke("quicListenOn", this.#id, optionsJson(merged)));
                } else {
                    await this.#ensureId(options, true);
                }
                this.#startPump();
                return this;
            }

            async connect(address, options) {
                if (typeof address !== "string" || address.length === 0) throw argType("address", address);
                if (this.#id !== null) {
                    const merged = this.#mergeOptions(options, false);
                    const info = parseResult(
                        await this._track(invoke("quicConnectOn", this.#id, address, optionsJson(merged))),
                    );
                    this.#startPump();
                    return this.#sessionFromConnect(info);
                }
                const merged = this.#mergeOptions(options, false);
                const info = parseResult(
                    await this._track(invoke("quicConnect", address, optionsJson(merged))),
                );
                if (info === null || typeof info.endpoint !== "number") throw closedError();
                this.#id = info.endpoint;
                this.#address = info.address;
                endpoints.add(this);
                this.#startPump();
                return this.#sessionFromConnect(info);
            }

            #sessionFromConnect(info) {
                if (info === null || typeof info.session !== "number") throw closedError();
                const session = new QuicSession(this, info.session, info);
                this.#sessions.set(info.session, session);
                return session;
            }

            #ensureKeepAlive() {
                if (this.#keepAlive !== null || this.#destroyed) return;
                const timer = timersMod !== null && timersMod !== undefined
                    && typeof timersMod.setInterval === "function"
                    ? timersMod.setInterval(() => {}, 60_000)
                    : null;
                if (timer === null) return;
                this.#keepAlive = timer;
                if (!this.#refed && typeof this.#keepAlive.unref === "function") {
                    this.#keepAlive.unref();
                }
            }

            #startPump() {
                if (this.#pumping || this.#destroyed || this.#id === null) return;
                this.#ensureKeepAlive();
                this.#pumping = true;
                const pending = invoke("quicEvent", this.#id);
                this._track(pending).then(
                    (raw) => {
                        this.#pumping = false;
                        if (this.#destroyed) return;
                        const event = parseResult(raw);
                        if (event !== null) this.#dispatch(event);
                        this.#startPump();
                    },
                    (error) => {
                        this.#pumping = false;
                        if (!this.#destroyed) this.emit("error", error);
                    },
                );
            }

            #sessionId(event) {
                return typeof event.session === "number" ? event.session : -1;
            }

            #session(event) {
                return this.#sessions.get(this.#sessionId(event)) ?? null;
            }

            #dispatch(event) {
                if (event.type === "session") {
                    const session = new QuicSession(this, event.session, event);
                    this.#sessions.set(event.session, session);
                    if (typeof this.#onsession === "function") this.#onsession.call(this, session);
                    return;
                }
                const session = this.#session(event);
                if (session === null) return;
                session._dispatch(event);
                if (event.type === "close") this.#sessions.delete(event.session);
            }

            async refreshStats() {
                if (this.#id === null) return this.#stats;
                const stats = parseResult(
                    await this._track(invoke("quicStats", this.#id, -1)),
                );
                if (stats !== null) this.#stats = statsSnapshot(stats);
                return this.#stats;
            }

            ref() {
                if (this.#keepAlive !== null && typeof this.#keepAlive.ref === "function") {
                    this.#keepAlive.ref();
                }
                if (this.#refed) return this;
                this.#refed = true;
                for (const entry of this.#pending) {
                    entry.refed = true;
                    applyRef(entry.pending, true);
                }
                return this;
            }

            unref() {
                if (this.#keepAlive !== null && typeof this.#keepAlive.unref === "function") {
                    this.#keepAlive.unref();
                }
                if (!this.#refed) return this;
                this.#refed = false;
                for (const entry of this.#pending) {
                    entry.refed = false;
                    applyRef(entry.pending, false);
                }
                return this;
            }

            async close() {
                if (this.#closed) return;
                this.#closed = true;
                endpoints.delete(this);
                for (const session of this.#sessions.values()) session._markClosing();
                if (this.#id !== null) {
                    await this._track(invoke("quicEndpointClose", this.#id));
                }
                for (const session of this.#sessions.values()) session._markClosed();
                this.#sessions.clear();
                this.#destroyed = true;
                if (this.#keepAlive !== null) {
                    if (timersMod !== null && timersMod !== undefined
                        && typeof timersMod.clearInterval === "function") {
                        timersMod.clearInterval(this.#keepAlive);
                    }
                    this.#keepAlive = null;
                }
                this.emit("close");
            }

            destroy() {
                if (this.#destroyed) return;
                this.#closed = true;
                this.#destroyed = true;
                endpoints.delete(this);
                if (this.#id !== null && typeof host.quicEndpointDestroy === "function") {
                    host.quicEndpointDestroy(this.#id);
                }
                for (const session of this.#sessions.values()) session._markClosed();
                this.#sessions.clear();
                if (this.#keepAlive !== null) {
                    if (timersMod !== null && timersMod !== undefined
                        && typeof timersMod.clearInterval === "function") {
                        timersMod.clearInterval(this.#keepAlive);
                    }
                    this.#keepAlive = null;
                }
                this.emit("close");
            }

            [symbolAsyncDispose]() {
                return this.close();
            }
        }

        class QuicSession extends EventEmitter {
            #endpoint;
            #id;
            #refed = true;
            #opened = false;
            #closed = false;
            #destroyed = false;
            #closing = false;
            #protocol = null;
            #hostname = null;
            #remote = null;
            #streams = new Map();
            #openResolve = null;
            #openReject = null;
            #closeResolve = null;
            #closeError = null;
            #autoEndpoint = false;
            #stats = objectFreeze({
                __proto__: null,
                bytesSent: 0n,
                bytesReceived: 0n,
                packetsSent: 0n,
                packetsReceived: 0n,
                rtt: 0n,
                cwnd: 0n,
                openStreams: 0n,
            });

            constructor(endpoint, id, info) {
                super();
                this.#endpoint = endpoint;
                this.#id = id;
                const remote = info !== null && typeof info === "object" ? ownOpt(info, "remote") : undefined;
                if (typeof remote === "string") this.#remote = remote;
                this.opened = new Promise((resolve, reject) => {
                    this.#openResolve = resolve;
                    this.#openReject = reject;
                });
                // Server sessions and callers that only observe events must not
                // trigger an unhandled rejection when a session closes before
                // the handshake. An explicit `await session.opened` still sees
                // the rejection.
                bootPromiseThen(this.opened, undefined, () => {});
                // Server sessions are already accepted; client sessions resolve
                // `opened` when the handshake event arrives.
                if (info !== null && typeof info === "object" && ownOpt(info, "connected") === true) {
                    this._markOpened(ownOpt(info, "protocol") ?? null, ownOpt(info, "servername") ?? null);
                }
            }

            get id() { return this.#id; }
            get protocol() { return this.#protocol; }
            get servername() { return this.#hostname; }
            get hostname() { return this.#hostname; }
            get remote() { return this.#remote; }
            get path() {
                return objectFreeze({ __proto__: null, local: null, remote: this.#remote });
            }
            get closed() { return this.#closed; }
            get closing() { return this.#closing; }
            get destroyed() { return this.#destroyed; }
            get stats() { return this.#stats; }

            get [Symbol.toStringTag]() { return "QuicSession"; }

            _endpointRef() { return this.#endpoint; }
            _keepAliveActive() { return this.#endpoint._keepAliveActive(); }
            _endpointId() { return this.#endpoint._id(); }
            _track(pending) { return this.#endpoint._track(pending); }

            _markOpened(protocol, servername) {
                if (this.#closed) return;
                this.#opened = true;
                this.#protocol = typeof protocol === "string" ? protocol : null;
                this.#hostname = typeof servername === "string" ? servername : null;
                this.emit("connect");
                if (this.#openResolve !== null) {
                    const resolve = this.#openResolve;
                    this.#openResolve = null;
                    this.#openReject = null;
                    resolve(this);
                }
            }

            _markClosing() {
                this.#closing = true;
                this.#closed = true;
                for (const stream of this.#streams.values()) stream._markDestroyed();
                this.#streams.clear();
            }

            _markClosed() {
                if (this.#closed && this.#destroyed) return;
                this.#closing = false;
                this.#closed = true;
                this.#destroyed = true;
                for (const stream of this.#streams.values()) stream._markDestroyed();
                this.#streams.clear();
                if (this.#openReject !== null) {
                    const reject = this.#openReject;
                    this.#openReject = null;
                    this.#openResolve = null;
                    reject(this.#closeError ?? closedError());
                }
                if (this.#closeResolve !== null) {
                    const resolve = this.#closeResolve;
                    this.#closeResolve = null;
                    resolve();
                }
                this.emit("close");
                if (this.#autoEndpoint) {
                    this.#autoEndpoint = false;
                    this.#endpoint.destroy();
                }
            }

            _autoDisposeEndpoint() {
                this.#autoEndpoint = true;
            }

            _dispatch(event) {
                switch (event.type) {
                    case "connected":
                        this._markOpened(event.protocol, event.servername);
                        break;
                    case "close": {
                        this.#closing = false;
                        this.#closed = true;
                        const graceful = event.code === "ERR_QUIC_LOCAL_CLOSE"
                            || (event.code === "ERR_QUIC_APPLICATION_CLOSED"
                                && (event.errorCode === 0 || event.errorCode === undefined));
                        const error = graceful
                            ? null
                            : new QuicError(event.message || "QUIC session closed", {
                                code: event.code,
                                errorCode: event.errorCode,
                                remote: event.remote,
                            });
                        this.#closeError = error;
                        if (error !== null) this.emit("error", error);
                        this._markClosed();
                        break;
                    }
                    case "stream": {
                        const stream = this.#stream(event.stream, event.direction, event.local === true);
                        if (event.local !== true) this.emit("stream", stream);
                        break;
                    }
                    case "reset": {
                        const stream = this.#stream(event.stream, null, false);
                        stream._onReset(event.errorCode);
                        break;
                    }
                    case "readable": {
                        const stream = this.#stream(event.stream, null, false);
                        stream._onReadable();
                        break;
                    }
                    case "writable": {
                        const stream = this.#streams.get(event.stream);
                        if (stream !== undefined) stream._onWritable(event.buffered);
                        break;
                    }
                    case "finished": {
                        const stream = this.#streams.get(event.stream);
                        if (stream !== undefined) stream._onFinished();
                        break;
                    }
                    case "stopped": {
                        const stream = this.#streams.get(event.stream);
                        if (stream !== undefined) stream._onStopped(event.errorCode);
                        break;
                    }
                    case "datagram": {
                        const data = host.bufferDecode(event.data, "base64");
                        this.emit("datagram", data);
                        break;
                    }
                    default:
                        break;
                }
            }

            #stream(id, direction, local) {
                let stream = this.#streams.get(id);
                if (stream === undefined) {
                    stream = new QuicStream(this, id, direction, local);
                    this.#streams.set(id, stream);
                }
                return stream;
            }

            async #open(direction, body) {
                if (this.#closed || this.#destroyed) throw closedError();
                const bidi = direction !== "uni";
                const result = parseResult(
                    await this.#endpoint._track(invoke("quicOpenStream", this.#id, bidi)),
                );
                if (result === null || typeof result.stream !== "number") throw closedError();
                const stream = this.#stream(result.stream, bidi ? "bidi" : "uni", true);
                if (body !== undefined) {
                    await stream.write(body);
                    await stream.end();
                }
                return stream;
            }

            openStream(options) {
                const direction = ownOpt(options ?? {}, "direction");
                if (direction !== undefined && direction !== "bidi" && direction !== "uni") {
                    throw quicError("ERR_INVALID_ARG_VALUE", "direction must be 'bidi' or 'uni'");
                }
                return this.#open(direction ?? "bidi", undefined);
            }

            createBidirectionalStream(options) {
                return this.#open("bidi", ownOpt(options ?? {}, "body"));
            }

            createUnidirectionalStream(options) {
                return this.#open("uni", ownOpt(options ?? {}, "body"));
            }

            async sendDatagram(data) {
                if (this.#closed || this.#destroyed) throw closedError();
                const bytes = toQuicBytes(data);
                await this.#endpoint._track(
                    invoke("quicSendDatagram", this.#id, bytes),
                );
            }

            async refreshStats() {
                const stats = await this.#endpoint._sessionStats(this.#id);
                if (stats !== null) this.#stats = statsSnapshot(stats);
                return this.#stats;
            }

            async close(code, reason) {
                if (this.#closed) {
                    if (this.#closeResolve === null) return;
                    await new Promise((resolve) => { this.#closeResolve = resolve; });
                    return;
                }
                const normalizedCode = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                const normalizedReason = reason === undefined ? "" : String(reason);
                if (normalizedReason.length > 1024) {
                    throw quicError("ERR_INVALID_ARG_VALUE", "reason must not exceed 1024 bytes", makeRangeError);
                }
                this.#closing = true;
                await this.#endpoint._track(
                    invoke("quicSessionClose", this.#id, normalizedCode, normalizedReason),
                );
                // The close frame is queued with the engine. Resolve the
                // caller immediately; a later `close` event is idempotent.
                this._markClosed();
            }

            destroy(error) {
                if (this.#destroyed) return;
                if (typeof host.quicSessionDestroy === "function") host.quicSessionDestroy(this.#id);
                this.#closing = false;
                this.#closed = true;
                this.#destroyed = true;
                for (const stream of this.#streams.values()) stream._markDestroyed();
                this.#streams.clear();
                if (error !== undefined) this.emit("error", error);
                if (this.#openReject !== null) {
                    const reject = this.#openReject;
                    this.#openReject = null;
                    this.#openResolve = null;
                    reject(this.#closeError ?? closedError());
                }
                if (this.#closeResolve !== null) {
                    const resolve = this.#closeResolve;
                    this.#closeResolve = null;
                    resolve();
                }
                this.emit("close");
            }

            ref() {
                this.#endpoint.ref();
                this.#refed = true;
                return this;
            }

            unref() {
                this.#endpoint.unref();
                this.#refed = false;
                return this;
            }

            sendHeaders() { throw notImplemented("sendHeaders"); }
            sendInformationalHeaders() { throw notImplemented("sendInformationalHeaders"); }
            sendTrailers() { throw notImplemented("sendTrailers"); }

            [symbolAsyncDispose]() {
                return this.close();
            }
        }

        function toQuicBytes(data) {
            if (typeof data === "string") {
                const bytes = host.bufferDecode(data, "utf8");
                if (taByteLengthOf(bytes) > MAX_UDP_PAYLOAD) {
                    throw quicError("EMSGSIZE", "QUIC datagram exceeds 65507 bytes", makeRangeError);
                }
                return bytes;
            }
            if (data === null || data === undefined || typeof data !== "object") throw argType("data", data);
            let buffer;
            let offset;
            let length;
            try {
                const tag = taTagOf(data);
                if (tag !== undefined) {
                    buffer = taBufferOf(data);
                    offset = taByteOffsetOf(data);
                    length = taByteLengthOf(data);
                } else {
                    buffer = dvBufferOf(data);
                    offset = dvByteOffsetOf(data);
                    length = dvByteLengthOf(data);
                }
            } catch {
                throw argType("data", data);
            }
            if (isSharedArrayBuffer(buffer)) throw argType("data", data);
            if (length > MAX_UDP_PAYLOAD) {
                throw quicError("EMSGSIZE", "QUIC datagram exceeds 65507 bytes", makeRangeError);
            }
            const out = new makeUint8Array(length);
            typedArraySet(out, new makeUint8Array(buffer, offset, length));
            return out;
        }

        class QuicStream extends EventEmitter {
            #session;
            #id;
            #direction;
            #local;
            #closed = false;
            #destroyed = false;
            #ended = false;
            #ending = false;
            #readEnded = false;
            #readable = false;
            #flowing = false;
            #reading = null;
            #bytesRead = 0;
            #bytesWritten = 0;
            #buffered = 0;
            #stats = objectFreeze({
                __proto__: null,
                bytesRead: 0n,
                bytesWritten: 0n,
                buffered: 0n,
            });

            constructor(session, id, direction, local) {
                super();
                this.#session = session;
                this.#id = id;
                this.#direction = direction === "uni" ? "uni" : "bidi";
                this.#local = local === true;
            }

            get id() { return this.#id; }
            get direction() { return this.#direction; }
            get closed() { return this.#closed; }
            get destroyed() { return this.#destroyed; }
            get readable() { return !this.#destroyed && !this.#readEnded; }
            get writable() { return !this.#destroyed && !this.#ended; }
            get stats() {
                this.#stats = objectFreeze({
                    __proto__: null,
                    bytesRead: BigInt(this.#bytesRead),
                    bytesWritten: BigInt(this.#bytesWritten),
                    buffered: BigInt(this.#buffered),
                });
                return this.#stats;
            }

            get [Symbol.toStringTag]() { return "QuicStream"; }

            _onReadable() {
                this.#readable = true;
                this.emit("readable");
                if (!this.#flowing && this.listenerCount("data") > 0) {
                    this.#flowing = true;
                    this.#flow();
                }
            }

            _onWritable(buffered) {
                this.#buffered = typeof buffered === "number" ? buffered : 0;
                if (this.#buffered <= HIGH_WATER) this.emit("drain");
            }

            _onFinished() {
                this.emit("finish");
            }

            _onReset(code) {
                this.#readEnded = true;
                this.#closed = true;
                this.emit("error", new QuicError("Stream was reset by the peer", {
                    code: "ERR_QUIC_STREAM_RESET",
                    errorCode: code,
                    remote: true,
                }));
                this.emit("close");
            }

            _onStopped(code) {
                this.#ended = true;
                this.emit("error", new QuicError("Peer stopped the stream", {
                    code: "ERR_QUIC_STOPPED",
                    errorCode: code,
                    remote: true,
                }));
                this.emit("close");
            }

            _markDestroyed() {
                if (this.#destroyed) return;
                this.#closed = true;
                this.#destroyed = true;
                this.emit("close");
            }

            async #flow() {
                while (!this.#closed) {
                    let chunk;
                    try {
                        chunk = await this.read();
                    } catch (error) {
                        this.emit("error", error);
                        return;
                    }
                    if (chunk === null) return;
                    this.emit("data", chunk);
                }
            }

            async read() {
                if (this.#destroyed || this.#readEnded) return null;
                if (this.#reading !== null) return this.#reading;
                this.#reading = (async () => {
                    const raw = parseResult(
                        await this.#session._track(
                            invoke("quicRead", this.#session.id, this.#id, MAX_STREAM_BUFFER),
                        ),
                    );
                    this.#reading = null;
                    if (raw === null) return null;
                    if (raw.reset !== undefined && raw.reset !== null) {
                        this.#closed = true;
                        throw new QuicError("Stream was reset by the peer", {
                            code: "ERR_QUIC_STREAM_RESET",
                            errorCode: raw.reset,
                            remote: true,
                        });
                    }
                    if (raw.data !== undefined && typeof raw.data === "string" && raw.data.length > 0) {
                        const bytes = host.bufferDecode(raw.data, "base64");
                        this.#bytesRead += taByteLengthOf(bytes);
                        return bytes;
                    }
                    if (raw.fin === true) {
                        this.#readEnded = true;
                        this.emit("end");
                        if (this.#ended || this.#direction === "uni") this.#closed = true;
                        return null;
                    }
                    return null;
                })();
                try {
                    return await this.#reading;
                } finally {
                    this.#reading = null;
                }
            }

            async write(data) {
                if (this.#closed || this.#ended) throw closedError();
                const bytes = toQuicBytes(data);
                const result = parseResult(
                    await this.#session._track(
                        invoke("quicWrite", this.#session.id, this.#id, bytes),
                    ),
                );
                const buffered = result !== null && typeof result.buffered === "number"
                    ? result.buffered
                    : 0;
                this.#bytesWritten += taByteLengthOf(bytes);
                this.#buffered = buffered;
                return buffered <= HIGH_WATER;
            }

            async end(data) {
                if (this.#ending || this.#ended) return;
                if (data !== undefined) await this.write(data);
                this.#ending = true;
                await this.#session._track(
                    invoke("quicEnd", this.#session.id, this.#id),
                );
                this.#ended = true;
            }

            reset(code) {
                if (this.#destroyed) return;
                const normalized = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                this.#closed = true;
                void this.#session._track(
                    invoke("quicReset", this.#session.id, this.#id, normalized),
                );
            }

            stopSending(code) {
                if (this.#destroyed) return;
                const normalized = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                void this.#session._track(
                    invoke("quicStopSending", this.#session.id, this.#id, normalized),
                );
            }

            close() {
                this.destroy();
            }

            destroy() {
                if (this.#destroyed) return;
                this.reset(0);
                this._markDestroyed();
            }

            [symbolAsyncIterator]() {
                const stream = this;
                return {
                    [symbolAsyncIterator]() { return this; },
                    async next() {
                        const value = await stream.read();
                        if (value === null) return { done: true, value: undefined };
                        return { done: false, value };
                    },
                    async return() {
                        // Ending iteration stops reads only; a bidirectional
                        // stream's send side remains writable.
                        return { done: true, value: undefined };
                    },
                };
            }

            [symbolAsyncDispose]() {
                this.destroy();
            }
        }

        function connect(address, options) {
            if (typeof address !== "string" || address.length === 0) throw argType("address", address);
            const endpointOpt = ownOpt(options ?? {}, "endpoint");
            const ownsEndpoint = !(endpointOpt instanceof QuicEndpoint);
            const endpoint = ownsEndpoint ? new QuicEndpoint(endpointOpt ?? {}) : endpointOpt;
            const result = endpoint.connect(address, options);
            if (!ownsEndpoint) return result;
            return result.then((session) => {
                session._autoDisposeEndpoint();
                return session;
            });
        }

        function listen(onsession, options) {
            if (typeof onsession !== "function") throw argType("onsession", onsession);
            const endpointOpt = ownOpt(options ?? {}, "endpoint");
            const endpoint = endpointOpt instanceof QuicEndpoint
                ? endpointOpt
                : new QuicEndpoint(endpointOpt ?? {});
            return endpoint.listen(onsession, options);
        }

        function listEndpoints() {
            const out = [];
            let count = 0;
            for (const endpoint of endpoints) {
                defineDataProp(out, count, endpoint);
                count++;
            }
            return out;
        }

        quicMod = {
            connect,
            listen,
            listEndpoints,
            QuicEndpoint,
            QuicSession,
            QuicStream,
            QuicError,
            constants: QUIC_CONSTANTS,
        };
    }
