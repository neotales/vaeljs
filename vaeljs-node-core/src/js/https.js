    // -------------------------------------------------------------------------
    // node:https
    // -------------------------------------------------------------------------
    let httpsMod = null;

    if (typeof host.netTcpConnect === "function" && httpMod !== null && tlsMod != null) {
        const policyKeys = [
            "ca", "cert", "key", "servername", "minVersion", "maxVersion",
            "rejectUnauthorized", "ALPNProtocols", "ciphers", "checkServerIdentity",
            "pfx", "passphrase", "family", "maxCachedSessions",
        ];

        // Boot-captured intrinsics (R2-H3): poisoning
        // `String.prototype.charCodeAt`, `Number`, `Map.prototype.*`,
        // `Array.prototype[Symbol.iterator]`, or `Object.prototype`
        // TLS-option setters must never collapse isolated TLS pool keys,
        // inject TLS options, or disable session-cache accounting.
        const httpsBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
        const httpsNumberCoerce = typeof numberCoerce === "function" ? numberCoerce : Number;
        const httpsMapGet = httpsBootProtos && typeof httpsBootProtos.mapGetIntrinsic === "function"
            ? httpsBootProtos.mapGetIntrinsic
            : fnCallBind(Map.prototype.get);
        const httpsMapSet = httpsBootProtos && typeof httpsBootProtos.mapSetIntrinsic === "function"
            ? httpsBootProtos.mapSetIntrinsic
            : fnCallBind(Map.prototype.set);
        const httpsMapHas = httpsBootProtos && typeof httpsBootProtos.mapHasIntrinsic === "function"
            ? httpsBootProtos.mapHasIntrinsic
            : fnCallBind(Map.prototype.has);
        const httpsMapDelete = httpsBootProtos && typeof httpsBootProtos.mapDeleteIntrinsic === "function"
            ? httpsBootProtos.mapDeleteIntrinsic
            : fnCallBind(Map.prototype.delete);
        const httpsMapEntries = httpsBootProtos && typeof httpsBootProtos.mapEntriesIntrinsic === "function"
            ? httpsBootProtos.mapEntriesIntrinsic
            : fnCallBind(Map.prototype.entries);
        const httpsMapSizeGet = httpsBootProtos && typeof httpsBootProtos.mapSizeGet === "function"
            ? httpsBootProtos.mapSizeGet
            : null;
        const httpsMapIterNext = httpsBootProtos && typeof httpsBootProtos.mapIterProtoNext === "function"
            ? httpsBootProtos.mapIterProtoNext
            : null;
        const httpsSetValues = httpsBootProtos && typeof httpsBootProtos.setValuesIntrinsic === "function"
            ? httpsBootProtos.setValuesIntrinsic
            : fnCallBind(Set.prototype.values);
        const httpsSetIterNext = httpsBootProtos && typeof httpsBootProtos.setIterProtoNext === "function"
            ? httpsBootProtos.setIterProtoNext
            : null;

        function httpsMapSize(map) {
            if (httpsMapSizeGet !== null) {
                try { return httpsMapSizeGet(map); } catch { /* fall through */ }
            }
            return map.size;
        }

        function httpsSetForEach(set, fn) {
            if (!set) return;
            const iter = httpsSetValues(set);
            if (httpsSetIterNext !== null) {
                for (;;) {
                    const step = httpsSetIterNext(iter);
                    if (step.done) break;
                    fn(step.value);
                }
            } else {
                for (;;) {
                    const step = iter.next();
                    if (step.done) break;
                    fn(step.value);
                }
            }
        }

        function httpsCopyOwnIntoNull(target, source) {
            if (source && typeof source === "object") {
                const keys = objectKeys(source);
                for (let i = 0; i < keys.length; i++) {
                    defineDataProp(target, keys[i], source[keys[i]]);
                }
            }
            return target;
        }

        function httpsStripBrackets(hostValue) {
            const text = stringCoerce(hostValue);
            if (text.length >= 2 && bootStringCharCodeAt(text, 0) === 91 && bootStringCharCodeAt(text, text.length - 1) === 93) {
                return stringSlice(text, 1, text.length - 1);
            }
            return text;
        }
        const stringifyPolicy = JSON.stringify;

        function poolValue(value, allowArray = true) {
            if (value == null) return "u";
            if (typeof value === "string") return `s${stringifyPolicy(value)};`;
            if (typeof value === "boolean") return value ? "t" : "f";
            if (numberIsFinite(value)) return `n${value};`;
            if (allowArray && arrayIsArray(value) && value.length <= 32767) {
                let encoded = `a${value.length}:`;
                for (let i = 0; i < value.length; i++) encoded += poolValue(value[i], false);
                return encoded;
            }
            const bytes = readViewSlice(value);
            if (bytes !== null && isRealArrayBuffer(taBufferOf(bytes))) {
                return `b${host.bufferEncode(bytes, "base64")};`;
            }
            // Unknown or shared-backed material must reach native validation
            // on a new connection, not be equated with a valid pooled policy.
            throw new makeTypeError("TLS material cannot be pooled");
        }

        // Bounded LRU TLS session cache (Reviewer #5): tickets issued by
        // the 6A-1 TLS transport (`TLSSocket.getSession()`, both engines)
        // are retained per pool key up to `maxCachedSessions` entries and
        // replayed as the `session` connect option. Zero disables.
        function httpsSessionLookup(agent, key) {
            const cache = agent._sessionCache;
            if (!cache) return undefined;
            const ticket = httpsMapGet(cache, key);
            if (ticket !== undefined) {
                httpsMapDelete(cache, key);
                httpsMapSet(cache, key, ticket);
            }
            return ticket;
        }

        function httpsSessionStore(agent, key, ticket) {
            const cap = agent.maxCachedSessions;
            if (!(cap > 0)) return;
            let cache = agent._sessionCache;
            if (!cache) {
                cache = new makeMap();
                agent._sessionCache = cache;
            }
            if (httpsMapHas(cache, key)) httpsMapDelete(cache, key);
            httpsMapSet(cache, key, ticket);
            while (httpsMapSize(cache) > cap) {
                let oldest;
                let found = false;
                const iter = httpsMapEntries(cache);
                if (httpsMapIterNext !== null) {
                    const step = httpsMapIterNext(iter);
                    if (!step.done) { oldest = step.value[0]; found = true; }
                } else {
                    const step = iter.next();
                    if (!step.done) { oldest = step.value[0]; found = true; }
                }
                if (!found) break;
                httpsMapDelete(cache, oldest);
            }
        }

        class HttpsAgent extends httpMod.Agent {
            constructor(options = {}) {
                super(options);
                this.defaultPort = 443;
                this.protocol = "https:";
                weakMapSet(httpAgentTransports, this, "https:");
                this._tlsOptions = options && typeof options === "object" ? options : {};
                this.options = this._tlsOptions;
                const maxCachedOpt = ownOpt(this._tlsOptions, "maxCachedSessions");
                if (maxCachedOpt === undefined) {
                    this.maxCachedSessions = 100;
                } else {
                    const parsed = httpsNumberCoerce(maxCachedOpt);
                    this.maxCachedSessions = numberIsInteger(parsed) && parsed >= 0 ? parsed : 100;
                }
                this._sessionCache = new makeMap();
            }

            _connectionOptions(options) {
                const opts = options && typeof options === "object" ? options : {};
                // Null-prototype bag + defineDataProp for every field: a
                // polluted Object.prototype setter for ca / key /
                // rejectUnauthorized / servername cannot intercept a write
                // or inject a TLS option into pooled connections.
                const merged = objectCreate(null);
                defineDataProp(merged, "socket", ownOpt(opts, "socket") ?? ownOpt(this._tlsOptions, "socket"));
                defineDataProp(merged, "host", httpsStripBrackets(ownOpt(opts, "hostname") ?? ownOpt(opts, "host") ?? "localhost"));
                defineDataProp(merged, "port", httpsNumberCoerce(ownOpt(opts, "port") ?? 443));
                defineDataProp(merged, tlsHttp1Only, true);
                for (let i = 0; i < policyKeys.length; i++) {
                    const name = policyKeys[i];
                    defineDataProp(merged, name, ownOpt(opts, name) ?? ownOpt(this._tlsOptions, name));
                }
                const extraKeys = ["localAddress", "localPort", "socketPath"];
                for (let i = 0; i < extraKeys.length; i++) {
                    const name = extraKeys[i];
                    defineDataProp(merged, name, ownOpt(opts, name) ?? ownOpt(this._tlsOptions, name));
                }
                defineDataProp(merged, "rejectUnauthorized", merged.rejectUnauthorized !== false);
                if (merged.minVersion == null) defineDataProp(merged, "minVersion", tlsMod.DEFAULT_MIN_VERSION);
                if (merged.maxVersion == null) defineDataProp(merged, "maxVersion", tlsMod.DEFAULT_MAX_VERSION);
                if (merged.ALPNProtocols == null) defineDataProp(merged, "ALPNProtocols", ["http/1.1"]);
                let session = ownOpt(opts, "session") ?? ownOpt(this._tlsOptions, "session");
                if (session === undefined && this.maxCachedSessions > 0) {
                    const poolName = this._poolName(merged);
                    if (poolName !== null) session = httpsSessionLookup(this, poolName);
                }
                defineDataProp(merged, "session", session);
                return merged;
            }

            _poolName(effective) {
                if (effective.checkServerIdentity != null || effective.socket != null) return null;
                try {
                    let key = poolValue(effective.host) + poolValue(effective.port)
                        + poolValue(effective.localAddress) + poolValue(effective.localPort)
                        + poolValue(effective.socketPath);
                    for (let i = 0; i < policyKeys.length; i++) key += poolValue(effective[policyKeys[i]]);
                    // Hash the structured key rather than putting private key
                    // material in the public Agent.freeSockets property names.
                    return `https:${cryptoMod.createHash("sha256").update(key).digest("hex")}`;
                } catch {
                    return null;
                }
            }

            getName(options = {}) {
                const effective = this._connectionOptions(options);
                return this._poolName(effective) ?? super.getName(effective);
            }

            _acquireSocket(options, _name, _connect, request, onSocketAcquired) {
                const effective = this._connectionOptions(options);
                // Non-poolable requests (keepAlive off, or an unhashable
                // policy such as checkServerIdentity) pass null here: the
                // base Agent derives the shared origin bucket from
                // getName(options) while keeping entryPoolable separate,
                // so maxSockets still bounds them (L1).
                return super._acquireSocket(options, this.keepAlive ? this._poolName(effective) : null,
                    () => this.createConnection(options, undefined, effective), request, onSocketAcquired);
            }

            createConnection(options, cb, effective = this._connectionOptions(options)) {
                let eff = effective;
                const socketPath = ownOpt(eff, "socketPath");
                if (typeof socketPath === "string" && socketPath.length > 0) {
                    // 6A-1's tls.connect fails closed (ERR_NOT_IMPLEMENTED)
                    // on a `path` option: map socketPath onto it so an HTTPS
                    // Unix-socket request can never silently dial TCP
                    // host:port instead.
                    const withPath = httpsCopyOwnIntoNull(objectCreate(null), eff);
                    if (hasOwn(eff, tlsHttp1Only)) defineDataProp(withPath, tlsHttp1Only, eff[tlsHttp1Only]);
                    defineDataProp(withPath, "path", socketPath);
                    eff = withPath;
                }
                const sock = tlsMod.connect(eff, cb);
                try {
                    if (this.maxCachedSessions > 0 && sock && typeof sock.once === "function"
                        && typeof sock.getSession === "function") {
                        const poolName = this._poolName(effective);
                        if (poolName !== null) {
                            sock.once("secureConnect", () => {
                                try {
                                    const ticket = sock.getSession();
                                    if (ticket && ticket.length > 0) httpsSessionStore(this, poolName, ticket);
                                } catch { /* engines without tickets simply retain none */ }
                            });
                        }
                    }
                } catch { /* session capture is best-effort by design */ }
                return sock;
            }

            destroy() {
                this._sessionCache = new makeMap();
                super.destroy();
            }
        }

        const globalHttpsAgent = new HttpsAgent({ keepAlive: true });

        class HttpsServer extends tlsMod.Server {
            constructor(options, requestListener) {
                let opts = {};
                let listener = requestListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                let superOpts = opts;
                if (host.tlsAcceptsByteViews === true) {
                    superOpts = httpsCopyOwnIntoNull(objectCreate(null), opts);
                    defineDataProp(superOpts, "ALPNProtocols", ["http/1.1"]);
                }
                super(superOpts);
                this._httpNoDelay = ownOpt(opts, "noDelay") !== false;
                this.timeout = 0;
                const keepAliveTimeout = ownOpt(opts, "keepAliveTimeout");
                const headersTimeout = ownOpt(opts, "headersTimeout");
                const requestTimeout = ownOpt(opts, "requestTimeout");
                this.keepAliveTimeout = keepAliveTimeout === undefined ? 5000 : httpsNumberCoerce(keepAliveTimeout);
                this.headersTimeout = headersTimeout === undefined ? 60000 : httpsNumberCoerce(headersTimeout);
                this.requestTimeout = requestTimeout === undefined ? 300000 : httpsNumberCoerce(requestTimeout);
                this.maxHeadersCount = ownOpt(opts, "maxHeadersCount") ?? null;
                this.requireHostHeader = ownOpt(opts, "requireHostHeader") !== false;
                this.maxRequestsPerSocket = ownOpt(opts, "maxRequestsPerSocket") ?? 0;
                {
                    const maxHeaderSizeOpt = ownOpt(opts, "maxHeaderSize");
                    this.maxHeaderSize = maxHeaderSizeOpt === undefined ? 16384 : httpsNumberCoerce(maxHeaderSizeOpt);
                }
                this._httpIncomingMessageCtor = ownOpt(opts, "IncomingMessage");
                this._httpServerResponseCtor = ownOpt(opts, "ServerResponse");
                if (typeof listener === "function") {
                    this.on("request", listener);
                }
                this.on("secureConnection", (socket) => {
                    attachHttpConnection(this, socket);
                });
            }

            setTimeout(msecs = 120000, callback) {
                this.timeout = msecs;
                if (typeof callback === "function") {
                    this.on("timeout", callback);
                }
                if (this._connections) {
                    httpsSetForEach(this._connections, (socket) => {
                        if (socket && typeof socket.setTimeout === "function") {
                            socket.setTimeout(msecs);
                        }
                    });
                }
                return this;
            }

            closeAllConnections() {
                closeAllHttpConnections(this);
            }

            closeIdleConnections() {
                closeIdleHttpConnections(this);
            }

            [Symbol.asyncDispose]() {
                return new Promise((resolve) => {
                    try {
                        this.close(() => resolve());
                    } catch {
                        resolve();
                    }
                });
            }

            close(cb) {
                httpsSetForEach(this._connections, (socket) => {
                    if (socket._httpIdle) socket.destroy();
                });
                return super.close(cb);
            }
        }

        function httpsCreateServerFn(options, requestListener) {
            return new HttpsServer(options, requestListener);
        }

        function httpsRequestFn(urlOrOpts, optsOrCb, maybeCb) {
            return new httpMod.ClientRequest(urlOrOpts, optsOrCb, maybeCb, {
                protocol: "https:",
                port: 443,
                agent: globalHttpsAgent,
                agentCtor: HttpsAgent,
            });
        }

        function httpsGetFn(urlOrOpts, optsOrCb, maybeCb) {
            const req = httpsRequestFn(urlOrOpts, optsOrCb, maybeCb);
            req.end();
            return req;
        }

        httpsMod = objectFreeze({
            Agent: HttpsAgent,
            Server: HttpsServer,
            createServer: httpsCreateServerFn,
            get: httpsGetFn,
            globalAgent: globalHttpsAgent,
            request: httpsRequestFn,
        });
    }
