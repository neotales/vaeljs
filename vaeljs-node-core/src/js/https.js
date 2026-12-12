    // -------------------------------------------------------------------------
    // node:https
    // -------------------------------------------------------------------------
    let httpsMod = null;

    if (typeof host.netTcpConnect === "function" && httpMod !== null && tlsMod !== null) {
        class HttpsAgent extends httpMod.Agent {
            constructor(options = {}) {
                super(options);
                this.defaultPort = 443;
                this.protocol = "https:";
                this._tlsOptions = options && typeof options === "object" ? options : {};
            }

            getName(options = {}) {
                const base = super.getName(options);
                const opts = options && typeof options === "object" ? options : {};
                const mergedReject = ownOpt(opts, "rejectUnauthorized") !== undefined
                    ? ownOpt(opts, "rejectUnauthorized") !== false
                    : ownOpt(this._tlsOptions, "rejectUnauthorized") !== false;
                const servername = ownOpt(opts, "servername") ?? ownOpt(this._tlsOptions, "servername") ?? "";
                const pemMarker = (v) => {
                    if (!v) return "";
                    if (arrayIsArray(v)) return `a[${v.length}]:${v.map(pemMarker).join("|")}`;
                    if (typeof v === "string") return `s:${v.length}:${v}`;
                    if (v instanceof makeUint8Array || bootArrayBufferIsView(v)) {
                        return `b:${v.byteLength}:${host.bufferEncode(toBytes(v), "base64")}`;
                    }
                    return `u:${String(v)}`;
                };
                const caKey = pemMarker(ownOpt(opts, "ca") ?? ownOpt(this._tlsOptions, "ca"));
                const certKey = pemMarker(ownOpt(opts, "cert") ?? ownOpt(this._tlsOptions, "cert"));
                const minV = ownOpt(opts, "minVersion") ?? ownOpt(this._tlsOptions, "minVersion") ?? "";
                const maxV = ownOpt(opts, "maxVersion") ?? ownOpt(this._tlsOptions, "maxVersion") ?? "";
                const ciphers = ownOpt(opts, "ciphers") ?? ownOpt(this._tlsOptions, "ciphers");
                const cipherKey = host.tlsAcceptsByteViews === true && ciphers !== undefined ? ":custom-ciphers" : "";
                return `${base}:tls:${servername}:${mergedReject ? "1" : "0"}:${minV}:${maxV}:${caKey}:${certKey}${cipherKey}`;
            }

            createConnection(options, cb) {
                const merged = {
                    ...this._tlsOptions,
                    ...(options && typeof options === "object" ? options : {}),
                    port: Number((options && options.port) || 443),
                    host: (options && (options.hostname || options.host)) || "localhost",
                };
                // This facade speaks HTTP/1.1, never h2, regardless of the
                // caller's generic TLS ALPN list.
                if (host.tlsAcceptsByteViews === true) merged.ALPNProtocols = ["http/1.1"];
                return tlsMod.connect(merged, cb);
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
                this.keepAliveTimeout = 5000;
                this.headersTimeout = 60000;
                this.requestTimeout = 300000;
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
                return this;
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
