    // -------------------------------------------------------------------------
    // node:https (V8 only)
    // -------------------------------------------------------------------------
    let httpsMod = null;

    if (isV8 && httpMod !== null && tlsMod !== null) {
        class HttpsAgent extends httpMod.Agent {
            constructor(options = {}) {
                super(options);
                this.defaultPort = 443;
                this.protocol = "https:";
                this._tlsOptions = options && typeof options === "object" ? options : {};
            }

            createConnection(options, cb) {
                const merged = {
                    ...this._tlsOptions,
                    ...(options && typeof options === "object" ? options : {}),
                    port: Number((options && options.port) || 443),
                    host: (options && (options.hostname || options.host)) || "localhost",
                };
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
                super(opts);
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
