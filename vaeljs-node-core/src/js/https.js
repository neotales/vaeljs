    // -------------------------------------------------------------------------
    // node:https
    // -------------------------------------------------------------------------
    let httpsMod = null;

    if (typeof host.netTcpConnect === "function" && httpMod !== null && tlsMod !== null) {
        const policyKeys = [
            "ca", "cert", "key", "servername", "minVersion", "maxVersion",
            "rejectUnauthorized", "ALPNProtocols", "ciphers", "checkServerIdentity",
        ];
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

        class HttpsAgent extends httpMod.Agent {
            constructor(options = {}) {
                super(options);
                this.defaultPort = 443;
                this.protocol = "https:";
                httpAgentTransports.set(this, "https:");
                this._tlsOptions = options && typeof options === "object" ? options : {};
            }

            _connectionOptions(options) {
                const opts = options && typeof options === "object" ? options : {};
                const merged = {
                    socket: ownOpt(opts, "socket") ?? ownOpt(this._tlsOptions, "socket"),
                    host: String(ownOpt(opts, "hostname") ?? ownOpt(opts, "host") ?? "localhost"),
                    port: Number(ownOpt(opts, "port") ?? 443),
                    [tlsHttp1Only]: true,
                };
                for (const name of [...policyKeys, "localAddress", "localPort"]) {
                    merged[name] = ownOpt(opts, name) ?? ownOpt(this._tlsOptions, name);
                }
                merged.rejectUnauthorized = merged.rejectUnauthorized !== false;
                merged.minVersion ??= tlsMod.DEFAULT_MIN_VERSION;
                merged.maxVersion ??= tlsMod.DEFAULT_MAX_VERSION;
                merged.ALPNProtocols ??= ["http/1.1"];
                return merged;
            }

            _poolName(effective) {
                if (effective.checkServerIdentity != null || effective.socket != null) return null;
                try {
                    let key = poolValue(effective.host) + poolValue(effective.port)
                        + poolValue(effective.localAddress) + poolValue(effective.localPort);
                    for (const name of policyKeys) key += poolValue(effective[name]);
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

            _acquireSocket(options) {
                const effective = this._connectionOptions(options);
                return super._acquireSocket(options, this.keepAlive ? this._poolName(effective) : null,
                    () => this.createConnection(options, undefined, effective));
            }

            createConnection(options, cb, effective = this._connectionOptions(options)) {
                return tlsMod.connect(effective, cb);
            }
        }

        const globalHttpsAgent = new HttpsAgent();

        class HttpsServer extends tlsMod.Server {
            constructor(options, requestListener) {
                let opts = {};
                let listener = requestListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                super(host.tlsAcceptsByteViews === true ? { ...opts, ALPNProtocols: ["http/1.1"] } : opts);
                this.timeout = 0;
                const keepAliveTimeout = ownOpt(opts, "keepAliveTimeout");
                const headersTimeout = ownOpt(opts, "headersTimeout");
                const requestTimeout = ownOpt(opts, "requestTimeout");
                this.keepAliveTimeout = keepAliveTimeout === undefined ? 5000 : Number(keepAliveTimeout);
                this.headersTimeout = headersTimeout === undefined ? 60000 : Number(headersTimeout);
                this.requestTimeout = requestTimeout === undefined ? 300000 : Number(requestTimeout);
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
                    for (const socket of this._connections) {
                        if (socket && typeof socket.setTimeout === "function") {
                            socket.setTimeout(msecs);
                        }
                    }
                }
                return this;
            }

            closeAllConnections() {
                closeAllHttpConnections(this);
            }

            close(cb) {
                for (const socket of this._connections) {
                    if (socket._httpIdle) socket.destroy();
                }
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

        httpsMod = Object.freeze({
            Agent: HttpsAgent,
            Server: HttpsServer,
            createServer: httpsCreateServerFn,
            get: httpsGetFn,
            globalAgent: globalHttpsAgent,
            request: httpsRequestFn,
        });
    }
