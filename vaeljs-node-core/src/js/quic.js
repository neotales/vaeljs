    // -------------------------------------------------------------------------
    // node:quic (Transport-only Phase 1, V8 + Lite, native only)
    //
    // The host owns the sans-I/O QUIC engine, UDP socket, and timers. This
    // facade owns option validation, the event pump, EventEmitter semantics,
    // stream ordering, and ref/unref accounting. HTTP/3 and QPACK are Phase 2
    // and throw ERR_NOT_IMPLEMENTED.
    // -------------------------------------------------------------------------
    let quicMod = null;

    if (host.hasQuic === true && typeof host.quicConnect === "function") {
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
        // `host.bufferDecode` rejects inputs above 16 MiB of base64 (~12 MiB
        // raw), so never request a chunk whose encoding could exceed it.
        const MAX_READ_CHUNK = 8 * 1024 * 1024;
        const HIGH_WATER = 1024 * 1024;
        const MAX_UDP_PAYLOAD = 65507;
        // Stream writes are bounded by the engine's 16 MiB per-stream send
        // backlog, not by the datagram size (NQUIC-04).
        const MAX_STREAM_WRITE_BYTES = 16 * 1024 * 1024;
        const endpoints = new Set();
        const jsonParse = JSON.parse;
        const jsonStringify = bootProtos.jsonStringifyIntrinsic;
        const PromiseCtor = Promise;
        // Sec M5: every intrinsic below is boot-captured. `stringToLowerCase`,
        // `setAdd`, and `setForEach` are the `coreDeps` bindings destructured
        // by the lazy-group factory; Map/Set methods come from `bootProtos`
        // (`map*Intrinsic` / `set*Intrinsic`). Nothing here reads a live
        // `Map.prototype.*`, `Set.prototype.*`, `String.prototype.*`, or
        // `Function.prototype.call` property, so guest replacement of those
        // prototypes cannot hijack QUIC bookkeeping or teardown.
        const mapGet = bootProtos.mapGetIntrinsic;
        const mapSet = bootProtos.mapSetIntrinsic;
        const mapDelete = bootProtos.mapDeleteIntrinsic;
        const mapClear = bootProtos.mapClearIntrinsic;
        const mapForEach = bootProtos.mapForEach;
        const setDelete = bootProtos.setDeleteIntrinsic;
        const symbolAsyncDispose = typeof Symbol.asyncDispose === "symbol"
            ? Symbol.asyncDispose
            : Symbol.for("nodejs.asyncDispose");
        const symbolAsyncIterator = Symbol.asyncIterator;
        // NQUIC-15: route emitter entry points through the boot-captured
        // intrinsics so a guest replacing `EventEmitter.prototype.emit` /
        // `listenerCount` cannot silence `"close"`/`"connect"`/`"stream"`
        // delivery or break teardown. User callbacks are invoked through
        // the boot-captured `reflectApplyIntrinsic`, never
        // `Function.prototype.call`.
        const eeEmitFn = __vaelBootEeProtos.emit;
        const eeListenerCountFn = __vaelBootEeProtos.listenerCount;

        // Emits without letting a throwing listener escape internal state
        // transitions. `"error"` still reaches registered listeners.
        function emitGuarded(target, name, ...args) {
            try {
                return eeEmitFn(target, name, ...args);
            } catch {
                return false;
            }
        }

        function fireAndForget(promise) {
            bootPromiseThen(promise, undefined, () => {});
        }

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
            return host.bufferEncode(new makeUint8Array(buffer, offset, length), "base64");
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

        // Sec M5: serialize normalized options field-by-field using the
        // boot-captured `jsonStringify` (`bootProtos.jsonStringifyIntrinsic`) on
        // primitive strings/numbers/booleans only, joining array items
        // manually. `JSON.stringify` on a primitive never consults
        // `Object.prototype.toJSON` or `Array.prototype.toJSON`, and no
        // object/array value is ever handed to it — so a guest-installed
        // `toJSON` hijack cannot drop or alter pinned `ca`/`alpn`/`certs`/
        // `keys` (or any other option) values.
        function optionsJson(options) {
            let out = "{";
            let first = true;
            const keys = objectKeys(options);
            for (let index = 0; index < keys.length; index++) {
                const key = keys[index];
                const value = ownOpt(options, key);
                if (value === undefined) continue;
                let encoded;
                if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
                    encoded = jsonStringify(value);
                } else if (arrayIsArray(value)) {
                    let joined = "[";
                    for (let itemIndex = 0; itemIndex < value.length; itemIndex++) {
                        if (itemIndex > 0) joined += ",";
                        joined += jsonStringify(ownOpt(value, itemIndex));
                    }
                    encoded = joined + "]";
                } else {
                    // Normalized options contain only primitives and
                    // primitive arrays; skip anything else rather than
                    // serializing through a guest-visible `toJSON`.
                    continue;
                }
                if (encoded === undefined) continue;
                if (!first) out += ",";
                first = false;
                out += jsonStringify(key) + ":" + encoded;
            }
            return out + "}";
        }

        function invoke(name, ...args) {
            const result = host[name](...args);
            if (result instanceof PromiseCtor) {
                return { promise: result, token: null };
            }
            if (result !== null && typeof result === "object") {
                const promise = ownOpt(result, 0);
                if (promise !== undefined) {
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
            const parsed = typeof value === "string" ? jsonParse(value) : value;
            if (parsed === null || typeof parsed !== "object" || arrayIsArray(parsed)) return parsed;
            // Host results are plain objects that inherit `Object.prototype`.
            // Rebuild them with a null prototype so guest tampering (for
            // example `Object.prototype.reset = 1`) cannot forge fields.
            const out = { __proto__: null };
            const keys = objectKeys(parsed);
            for (let index = 0; index < keys.length; index++) {
                const key = keys[index];
                defineDataProp(out, key, ownOpt(parsed, key));
            }
            return out;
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
                defineDataProp(this, "name", "QuicError");
                const opts = options !== null && typeof options === "object" ? options : {};
                const code = typeof ownOpt(opts, "code") === "string" ? ownOpt(opts, "code") : "ERR_QUIC";
                defineDataProp(this, "code", code);
                defineDataProp(this, "errno", code);
                defineDataProp(this, "errorCode", ownOpt(opts, "errorCode") ?? 0);
                defineDataProp(this, "remote", ownOpt(opts, "remote") === true);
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
            #closePromise = null;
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
                const promise = pending.promise;
                if (promise === null || promise === undefined
                    || (typeof promise !== "object" && typeof promise !== "function")) {
                    return bootPromiseResolve(promise);
                }
                const entry = { pending, refed: this.#refed };
                setAdd(this.#pending, entry);
                applyRef(pending, entry.refed);
                bootPromiseThen(promise,
                    () => { setDelete(this.#pending, entry); },
                    () => { setDelete(this.#pending, entry); });
                return promise;
            }

            #mergeOptions(options) {
                if (options === undefined || options === null) return this.#options;
                // NQUIC-18: normalize the override without injecting the
                // `rejectUnauthorized: true` default. Otherwise passing any
                // per-call options object (even `{}`) silently overrides a
                // constructor-level `rejectUnauthorized: false`, while
                // passing none keeps it. The engine still defaults to
                // verifying when neither layer sets the key.
                const override = normalizeOptions(options, null);
                const merged = { __proto__: null };
                const mergeInto = (source) => {
                    const keys = objectKeys(source);
                    for (let index = 0; index < keys.length; index++) {
                        const key = keys[index];
                        if (ownOpt(source, key) !== undefined) merged[key] = ownOpt(source, key);
                    }
                };
                mergeInto(this.#options);
                mergeInto(override);
                return merged;
            }

            async #ensureId(options, listen) {
                if (this.#id !== null) return this.#id;
                const merged = this.#mergeOptions(options);
                const info = parseResult(await this._track(invoke("quicListen", optionsJson(merged))));
                if (info === null || typeof info.id !== "number") throw closedError();
                this.#id = info.id;
                this.#address = info.address;
                setAdd(endpoints, this);
                return this.#id;
            }

            async listen(onsession, options) {
                if (typeof onsession !== "function") throw argType("onsession", onsession);
                // NQUIC-18: honor a documented `endpoint` option by
                // delegating to that endpoint instead of silently ignoring it.
                const listenEndpointOpt = ownOpt(options ?? {}, "endpoint");
                if (listenEndpointOpt instanceof QuicEndpoint && listenEndpointOpt !== this) {
                    return listenEndpointOpt.listen(onsession, options);
                }
                if (this.#closed) throw closedError();
                this.#onsession = onsession;
                if (this.#id !== null) {
                    const merged = this.#mergeOptions(options);
                    await this._track(invoke("quicListenOn", this.#id, optionsJson(merged)));
                } else {
                    await this.#ensureId(options, true);
                }
                this.#startPump();
                return this;
            }

            async connect(address, options) {
                if (typeof address !== "string" || address.length === 0) throw argType("address", address);
                const connectEndpointOpt = ownOpt(options ?? {}, "endpoint");
                if (connectEndpointOpt instanceof QuicEndpoint && connectEndpointOpt !== this) {
                    return connectEndpointOpt.connect(address, options);
                }
                if (this.#id !== null) {
                    const merged = this.#mergeOptions(options);
                    const info = parseResult(
                        await this._track(invoke("quicConnectOn", this.#id, address, optionsJson(merged))),
                    );
                    this.#startPump();
                    return this.#sessionFromConnect(info);
                }
                const merged = this.#mergeOptions(options);
                const info = parseResult(
                    await this._track(invoke("quicConnect", address, optionsJson(merged))),
                );
                if (info === null || typeof info.endpoint !== "number") throw closedError();
                this.#id = info.endpoint;
                this.#address = info.address;
                setAdd(endpoints, this);
                this.#startPump();
                return this.#sessionFromConnect(info);
            }

            #sessionFromConnect(info) {
                if (info === null || typeof info.session !== "number") throw closedError();
                const session = new QuicSession(this, info.session, info);
                mapSet(this.#sessions, info.session, session);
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

            #stopKeepAlive() {
                if (this.#keepAlive === null) return;
                const timer = this.#keepAlive;
                this.#keepAlive = null;
                try {
                    if (timersMod !== null && timersMod !== undefined
                        && typeof timersMod.clearInterval === "function") {
                        timersMod.clearInterval(timer);
                    }
                } catch {
                    // Timer teardown must never throw out of a close path.
                }
            }

            #startPump() {
                if (this.#pumping || this.#destroyed || this.#id === null) return;
                this.#ensureKeepAlive();
                this.#pumping = true;
                const pending = invoke("quicEvent", this.#id);
                bootPromiseThen(this._track(pending),
                    (raw) => {
                        this.#pumping = false;
                        if (this.#destroyed) return;
                        let event = null;
                        try {
                            event = parseResult(raw);
                        } catch {
                            event = null;
                        }
                        // NQUIC-12: `null` means the native endpoint is
                        // gone. Restarting unconditionally would spin a
                        // fresh op per microtask until `#destroyed` flips
                        // (and strand a parked Lite op). Treat it as
                        // terminal for this pump.
                        if (event === null) {
                            this.#stopKeepAlive();
                            return;
                        }
                        try {
                            this.#dispatch(event);
                        } catch {
                            // A throwing user listener must never stop the pump.
                        }
                        this.#startPump();
                    },
                    (error) => {
                        this.#pumping = false;
                        if (this.#destroyed) return;
                        // NQUIC-03: transmit backpressure is transient
                        // load, never fatal to the endpoint pump. Retry
                        // once on a later tick instead of dying silently.
                        // Sec M5: read `code` through the boot-captured
                        // own-property helper, never the prototype chain —
                        // a guest `Object.prototype.code =
                        // "ERR_QUIC_BACKPRESSURE"` must not turn every pump
                        // failure into an infinite retry loop.
                        if (error !== null && (typeof error === "object" || typeof error === "function")
                            && ownOpt(error, "code") === "ERR_QUIC_BACKPRESSURE") {
                            const retry = () => {
                                if (!this.#destroyed) this.#startPump();
                            };
                            if (timersMod !== null && timersMod !== undefined
                                && typeof timersMod.setTimeout === "function") {
                                const retryTimer = timersMod.setTimeout(retry, 0);
                                if (!this.#refed && retryTimer !== null && retryTimer !== undefined
                                    && typeof retryTimer.unref === "function") {
                                    retryTimer.unref();
                                }
                            } else {
                                bootPromiseThen(bootPromiseResolve(undefined), retry, retry);
                            }
                            return;
                        }
                        // The pump is dead; release the keep-alive timer so an
                        // idle process can still exit.
                        this.#stopKeepAlive();
                        emitGuarded(this, "error", error);
                    },
                );
            }

            #sessionId(event) {
                return typeof event.session === "number" ? event.session : -1;
            }

            #session(event) {
                return mapGet(this.#sessions, this.#sessionId(event)) ?? null;
            }

            #dispatch(event) {
                if (event.type === "session") {
                    const session = new QuicSession(this, event.session, event);
                    mapSet(this.#sessions, event.session, session);
                    // NQUIC-02: a session that arrives while `close()` is in
                    // flight must not become a live, unclosable session.
                    if (this.#closed) {
                        session._markClosed();
                        return;
                    }
                    if (typeof this.#onsession === "function") {
                        try {
                            reflectApplyIntrinsic(this.#onsession, this, [session]);
                        } catch {
                            // User callback failures must not stop other sessions.
                        }
                    }
                    return;
                }
                const session = this.#session(event);
                if (session === null) return;
                session._dispatch(event);
                if (event.type === "close") mapDelete(this.#sessions, event.session);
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
                setForEach(this.#pending, (entry) => {
                    entry.refed = true;
                    applyRef(entry.pending, true);
                });
                return this;
            }

            unref() {
                if (this.#keepAlive !== null && typeof this.#keepAlive.unref === "function") {
                    this.#keepAlive.unref();
                }
                if (!this.#refed) return this;
                this.#refed = false;
                setForEach(this.#pending, (entry) => {
                    entry.refed = false;
                    applyRef(entry.pending, false);
                });
                return this;
            }

            async close() {
                if (this.#closed) {
                    if (this.#closePromise !== null) await this.#closePromise;
                    return;
                }
                this.#closed = true;
                setDelete(endpoints, this);
                mapForEach(this.#sessions, (session) => {
                    session._markClosing();
                });
                const id = this.#id;
                this.#closePromise = (async () => {
                    try {
                        if (id !== null) await this._track(invoke("quicEndpointClose", id));
                    } finally {
                        // NQUIC-02: mark every session present at completion
                        // time, including any created while the close was in
                        // flight (marking only the snapshot above would
                        // otherwise drop them from the map without
                        // `_markClosed()`, leaving `session.opened` pending
                        // forever).
                        mapForEach(this.#sessions, (session) => session._markClosed());
                        mapClear(this.#sessions);
                        this.#destroyed = true;
                        this.#stopKeepAlive();
                        emitGuarded(this, "close");
                        this.#closePromise = null;
                    }
                })();
                await this.#closePromise;
            }

            destroy() {
                if (this.#destroyed) return;
                this.#closed = true;
                this.#destroyed = true;
                setDelete(endpoints, this);
                if (this.#id !== null && typeof host.quicEndpointDestroy === "function") {
                    host.quicEndpointDestroy(this.#id);
                }
                mapForEach(this.#sessions, (session) => session._markClosed());
                mapClear(this.#sessions);
                this.#stopKeepAlive();
                emitGuarded(this, "close");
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
            #closePromise = null;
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
                if (this.#openResolve !== null) {
                    const resolve = this.#openResolve;
                    this.#openResolve = null;
                    this.#openReject = null;
                    resolve(this);
                }
                emitGuarded(this, "connect");
            }

            _markClosing() {
                this.#closing = true;
                this.#closed = true;
                mapForEach(this.#streams, (stream) => stream._markDestroyed());
                mapClear(this.#streams);
            }

            _markClosed() {
                if (this.#closed && this.#destroyed) return;
                this.#closing = false;
                this.#closed = true;
                this.#destroyed = true;
                mapForEach(this.#streams, (stream) => stream._markDestroyed());
                mapClear(this.#streams);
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
                emitGuarded(this, "close");
                if (this.#autoEndpoint) {
                    this.#autoEndpoint = false;
                    this.#endpoint.destroy();
                }
            }

            _retireStream(id) {
                if (this.#closed || this.#destroyed) return;
                mapDelete(this.#streams, id);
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
                        // Close state must be final before any user listener
                        // runs, so a throwing/unlistened "error" cannot hang
                        // `opened` or the event pump.
                        this._markClosed();
                        if (error !== null) emitGuarded(this, "error", error);
                        break;
                    }
                    case "stream": {
                        const stream = this.#stream(event.stream, event.direction, event.local === true);
                        if (event.local !== true) emitGuarded(this, "stream", stream);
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
                        const stream = mapGet(this.#streams, event.stream);
                        if (stream !== undefined) stream._onWritable(event.buffered);
                        break;
                    }
                    case "finished": {
                        const stream = mapGet(this.#streams, event.stream);
                        if (stream !== undefined) stream._onFinished();
                        break;
                    }
                    case "stopped": {
                        const stream = mapGet(this.#streams, event.stream);
                        if (stream !== undefined) stream._onStopped(event.errorCode);
                        break;
                    }
                    case "datagram": {
                        const data = host.bufferDecode(event.data, "base64");
                        emitGuarded(this, "datagram", data);
                        break;
                    }
                    default:
                        break;
                }
            }

            #stream(id, direction, local) {
                let stream = mapGet(this.#streams, id);
                if (stream === undefined) {
                    stream = new QuicStream(this, id, direction, local);
                    mapSet(this.#streams, id, stream);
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
                const dirOpts = options ?? {};
                const direction = ownOpt(dirOpts, "direction");
                if (direction !== undefined && direction !== "bidi" && direction !== "uni") {
                    throw quicError("ERR_INVALID_ARG_VALUE", "direction must be 'bidi' or 'uni'");
                }
                return this.#open(direction ?? "bidi", ownOpt(dirOpts, "body"));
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
                if (this.#closed || this.#closing) {
                    if (this.#closePromise !== null) await this.#closePromise;
                    return;
                }
                const normalizedCode = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                const normalizedReason = reason === undefined ? "" : String(reason);
                // QUIC close reasons are length-delimited in bytes, not UTF-16
                // code units.
                let reasonBytes = 0;
                for (let index = 0; index < normalizedReason.length; index++) {
                    const point = normalizedReason.codePointAt(index);
                    if (point >= 0x10000) index++;
                    reasonBytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
                }
                if (reasonBytes > 1024) {
                    throw quicError("ERR_INVALID_ARG_VALUE", "reason must not exceed 1024 bytes", makeRangeError);
                }
                this.#closing = true;
                this.#closePromise = (async () => {
                    try {
                        await this.#endpoint._track(
                            invoke("quicSessionClose", this.#id, normalizedCode, normalizedReason),
                        );
                    } finally {
                        this.#closePromise = null;
                        // The close frame is queued with the engine. Finish the
                        // caller now; a later `close` event is idempotent.
                        this._markClosed();
                    }
                })();
                await this.#closePromise;
            }

            destroy(error) {
                if (this.#destroyed) return;
                if (typeof host.quicSessionDestroy === "function") host.quicSessionDestroy(this.#id);
                this.#closing = false;
                this.#closed = true;
                this.#destroyed = true;
                mapForEach(this.#streams, (stream) => stream._markDestroyed());
                mapClear(this.#streams);
                if (error !== undefined) emitGuarded(this, "error", error);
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
                emitGuarded(this, "close");
                if (this.#autoEndpoint) {
                    this.#autoEndpoint = false;
                    this.#endpoint.destroy();
                }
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

        function toQuicBytes(data, cap = MAX_UDP_PAYLOAD, label = "QUIC datagram") {
            if (typeof data === "string") {
                const bytes = host.bufferDecode(data, "utf8");
                if (taByteLengthOf(bytes) > cap) {
                    throw quicError("EMSGSIZE", `${label} exceeds ${cap} bytes`, makeRangeError);
                }
                return bytes;
            }
            if (data === null || data === undefined || typeof data !== "object") throw argType("data", data);
            let buffer;
            let offset;
            let length;
            try {
                if (data instanceof makeArrayBuffer) {
                    buffer = data;
                    offset = 0;
                    length = abByteLengthOf(data);
                } else {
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
                }
            } catch {
                throw argType("data", data);
            }
            if (isSharedArrayBuffer(buffer)) throw argType("data", data);
            if (length > cap) {
                throw quicError("EMSGSIZE", `${label} exceeds ${cap} bytes`, makeRangeError);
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
            #stoppedCode = null;
            #destroyed = false;
            #ended = false;
            #ending = false;
            #readEnded = false;
            #readable = false;
            #flowing = false;
            #reading = null;
            #retired = false;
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
                eeEmitFn(this, "readable");
                if (!this.#flowing && eeListenerCountFn(this, "data") > 0) {
                    this.#flowing = true;
                    this.#flow();
                }
            }

            _onWritable(buffered) {
                this.#buffered = typeof buffered === "number" ? buffered : 0;
                if (this.#buffered <= HIGH_WATER) eeEmitFn(this, "drain");
            }

            _onFinished() {
                this.#ended = true;
                this.#maybeRetire();
                emitGuarded(this, "finish");
            }

            _onReset(code) {
                this.#readEnded = true;
                this.#closed = true;
                const error = new QuicError("Stream was reset by the peer", {
                    code: "ERR_QUIC_STREAM_RESET",
                    errorCode: code,
                    remote: true,
                });
                this.#maybeRetire();
                emitGuarded(this, "error", error);
                emitGuarded(this, "close");
            }

            _onStopped(code) {
                // NQUIC-13: STOP_SENDING ends only our send half. Close the
                // write side, but leave the read half open: the native
                // engine keeps it inside Quinn's flow-controlled receive
                // window, so bytes the peer sends after the stop remain
                // readable until the peer's FIN/RESET (or a local
                // destroy/stopSending), and `readable` stays true until
                // then. The error is still delivered; `close` fires when
                // the read side actually ends (see `read()`).
                this.#stoppedCode = code;
                this.#ended = true;
                const error = new QuicError("Peer stopped the stream", {
                    code: "ERR_QUIC_STOPPED",
                    errorCode: code,
                    remote: true,
                });
                this.#maybeRetire();
                emitGuarded(this, "error", error);
            }

            _markDestroyed() {
                if (this.#destroyed) return;
                this.#readEnded = true;
                this.#closed = true;
                this.#destroyed = true;
                emitGuarded(this, "close");
            }

            // Removes this wrapper from the session once both halves are done,
            // so long-lived sessions do not retain every retired stream.
            #maybeRetire() {
                if (this.#retired) return;
                const readDone = this.#readEnded
                    || (!this.#bidi() && this.#local);
                const writeDone = this.#ended
                    || (!this.#bidi() && !this.#local);
                if (!readDone || !writeDone) return;
                this.#retired = true;
                this.#session._retireStream(this.#id);
            }

            #bidi() {
                return this.#direction === "bidi";
            }

            async #flow() {
                while (!this.#closed) {
                    let chunk;
                    try {
                        chunk = await this.read();
                    } catch (error) {
                        eeEmitFn(this, "error", error);
                        return;
                    }
                    if (chunk === null) return;
                    eeEmitFn(this, "data", chunk);
                }
            }

            async read() {
                if (this.#destroyed || this.#readEnded) return null;
                if (this.#reading !== null) return this.#reading;
                this.#reading = (async () => {
                    let raw;
                    try {
                        raw = parseResult(
                            await this.#session._track(
                                invoke("quicRead", this.#session.id, this.#id, MAX_READ_CHUNK),
                            ),
                        );
                    } catch (error) {
                        this.#reading = null;
                        // A destroyed stream's parked read must settle instead
                        // of surfacing the engine's closed-stream error.
                        if (this.#destroyed) return null;
                        // NQUIC-13: once the receive half finally ends the
                        // native slot retires, so a later read may surface
                        // ERR_QUIC_STREAM_CLOSED natively. Map it to the
                        // stopped error the wrapper already observed and
                        // finish the read half (mirrors the write() mapping).
                        const codeDesc = error !== null && typeof error === "object"
                            ? getOwnPropertyDescriptor(error, "code")
                            : undefined;
                        if (this.#stoppedCode !== null && codeDesc !== undefined
                            && hasOwn(codeDesc, "value") && codeDesc.value === "ERR_QUIC_STREAM_CLOSED") {
                            const wasClosed = this.#closed;
                            this.#closed = true;
                            this.#readEnded = true;
                            this.#ended = true;
                            this.#maybeRetire();
                            if (!wasClosed) emitGuarded(this, "close");
                            throw this.#stoppedError();
                        }
                        throw error;
                    }
                    this.#reading = null;
                    if (raw !== null && raw.stopped !== undefined && raw.stopped !== null) {
                        // Defensive: the engine now reports a stop on the
                        // read path only when the read half itself is
                        // finished, so reaching this branch means the read
                        // half is truly over.
                        this.#stoppedCode = raw.stopped;
                        const wasClosed = this.#closed;
                        this.#closed = true;
                        this.#readEnded = true;
                        this.#ended = true;
                        this.#maybeRetire();
                        if (!wasClosed) emitGuarded(this, "close");
                        throw this.#stoppedError();
                    }
                    if (this.#destroyed) return null;
                    // The reset result belongs to this parked read even if
                    // the event pump's `_onReset` ran first and already set
                    // `#readEnded` (NQUIC-05): throw it here, and let the
                    // entry guard above return `null` for later reads.
                    if (raw !== null && raw.reset !== undefined && raw.reset !== null) {
                        // NQUIC-05: retire on reset exactly like the
                        // event-driven `_onReset` path, so `readable` goes
                        // false, the wrapper leaves the session map, and a
                        // later `read()` returns `null` instead of throwing.
                        this.#readEnded = true;
                        this.#closed = true;
                        this.#maybeRetire();
                        throw new QuicError("Stream was reset by the peer", {
                            code: "ERR_QUIC_STREAM_RESET",
                            errorCode: raw.reset,
                            remote: true,
                        });
                    }
                    if (this.#readEnded) return null;
                    if (raw === null) return null;
                    if (raw.data !== undefined && raw.data !== null
                        && !(typeof raw.data === "string" && raw.data.length === 0)) {
                        // NQUIC-09: hosts return a real `Uint8Array`; the
                        // base64-string branch is the legacy framing.
                        const bytes = typeof raw.data === "string"
                            ? host.bufferDecode(raw.data, "base64")
                            : raw.data;
                        this.#bytesRead += taByteLengthOf(bytes);
                        return bytes;
                    }
                    if (raw.fin === true) {
                        this.#readEnded = true;
                        emitGuarded(this, "end");
                        if (this.#ended || this.#direction === "uni") this.#closed = true;
                        this.#maybeRetire();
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

            #stoppedError() {
                return new QuicError("Peer stopped the stream", {
                    code: "ERR_QUIC_STOPPED",
                    errorCode: this.#stoppedCode,
                    remote: true,
                });
            }

            async write(data) {
                if (this.#destroyed) throw closedError();
                if (this.#stoppedCode !== null) throw this.#stoppedError();
                if (this.#closed || this.#ended) throw closedError();
                const bytes = toQuicBytes(data, MAX_STREAM_WRITE_BYTES, "QUIC stream write");
                let result;
                try {
                    result = parseResult(
                        await this.#session._track(
                            invoke("quicWrite", this.#session.id, this.#id, bytes),
                        ),
                    );
                } catch (error) {
                    // A write submitted just before STOP_SENDING delivery
                    // can be executed natively after the engine has
                    // retired the stream slot (and Quinn has forgotten
                    // its stop reason once RESET_STREAM is ACKed), which
                    // surfaces as ERR_QUIC_STREAM_CLOSED natively. Once
                    // this wrapper has observed the stop, the stopped
                    // error is the deterministic mapping for that write.
                    const codeDesc = error !== null && typeof error === "object"
                        ? getOwnPropertyDescriptor(error, "code")
                        : undefined;
                    if (this.#stoppedCode !== null && codeDesc !== undefined && hasOwn(codeDesc, "value") && codeDesc.value === "ERR_QUIC_STREAM_CLOSED") {
                        throw this.#stoppedError();
                    }
                    throw error;
                }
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
                this.#ending = false;
                this.#ended = true;
                this.#maybeRetire();
            }

            reset(code) {
                if (this.#destroyed) return;
                if (!this.#bidi() && !this.#local) {
                    throw quicError("ERR_QUIC_STREAM_CLOSED", "Peer unidirectional stream has no send side");
                }
                if (this.#ended) return;
                const normalized = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                this.#closed = true;
                this.#ended = true;
                fireAndForget(this.#session._track(
                    invoke("quicReset", this.#session.id, this.#id, normalized),
                ));
                this.#maybeRetire();
            }

            stopSending(code) {
                if (this.#destroyed) return;
                if (!this.#bidi() && this.#local) {
                    throw quicError("ERR_QUIC_STREAM_CLOSED", "Local unidirectional stream has no receive side");
                }
                if (this.#readEnded) return;
                const normalized = code === undefined ? 0 : checkInt("code", code, 0, 0xffffffffffff);
                this.#readEnded = true;
                fireAndForget(this.#session._track(
                    invoke("quicStopSending", this.#session.id, this.#id, normalized),
                ));
                this.#maybeRetire();
            }

            close() {
                this.destroy();
            }

            destroy() {
                if (this.#destroyed) return;
                // Reset only a send half that exists and is still open, and
                // stop only a receive half that exists and is still open.
                if ((this.#bidi() || this.#local) && !this.#ended) {
                    try { this.reset(0); } catch { /* no send side */ }
                }
                if ((this.#bidi() || !this.#local) && !this.#readEnded) {
                    try { this.stopSending(0); } catch { /* no receive side */ }
                }
                this.#readEnded = true;
                this.#ended = true;
                this._markDestroyed();
                if (!this.#retired) {
                    this.#retired = true;
                    this.#session._retireStream(this.#id);
                }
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
            return bootPromiseThen(result, (session) => {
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
            setForEach(endpoints, (endpoint) => {
                defineDataProp(out, count, endpoint);
                count++;
            });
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
