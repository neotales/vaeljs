    // -------------------------------------------------------------------------
    // node:tls
    // -------------------------------------------------------------------------
    let tlsMod = null;

    if (typeof host.netTcpConnect === "function" && netMod !== null) {
        // Preserve view boundaries. The Lite host rejects shared and detached
        // backing stores before copying; do not turn either into ordinary bytes.
        function tlsMaterial(value, limit = 0) {
            if (host.tlsAcceptsByteViews !== true) return value;
            const view = (item) => readViewSlice(item) ?? item;
            if (limit !== 0 && arrayIsArray(value) && value.length <= limit) {
                const out = [];
                for (let i = 0; i < value.length; i++) out.push(view(value[i]));
                return out;
            }
            return view(value);
        }
        const DEFAULT_CIPHERS =
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:"
            + "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256";
        const DEFAULT_ECDH_CURVE = "auto";
        const DEFAULT_MIN_VERSION = "TLSv1.2";
        const DEFAULT_MAX_VERSION = "TLSv1.3";

        const TLS_CIPHERS_LIST = Object.freeze([
            "tls_aes_256_gcm_sha384",
            "tls_chacha20_poly1305_sha256",
            "tls_aes_128_gcm_sha256",
            "ecdhe-rsa-aes128-gcm-sha256",
            "ecdhe-ecdsa-aes128-gcm-sha256",
        ]);

        const rootCertificates = Object.freeze(
            typeof host.tlsRootCertificates === "function" ? host.tlsRootCertificates().slice() : [],
        );

        function getCiphersFn() {
            return TLS_CIPHERS_LIST.slice();
        }

        function createSecureContextFn(options = {}) {
            if (options !== null && typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const opts = options || {};
            return {
                context: {
                    ca: ownOpt(opts, "ca"),
                    cert: ownOpt(opts, "cert"),
                    key: ownOpt(opts, "key"),
                    passphrase: ownOpt(opts, "passphrase"),
                    ciphers: ownOpt(opts, "ciphers") ?? DEFAULT_CIPHERS,
                    ecdhCurve: ownOpt(opts, "ecdhCurve") ?? DEFAULT_ECDH_CURVE,
                    minVersion: ownOpt(opts, "minVersion") ?? DEFAULT_MIN_VERSION,
                    maxVersion: ownOpt(opts, "maxVersion") ?? DEFAULT_MAX_VERSION,
                    ALPNProtocols: ownOpt(opts, "ALPNProtocols"),
                    rejectUnauthorized: ownOpt(opts, "rejectUnauthorized") !== false,
                },
            };
        }

        function matchRfc6125Hostname(hostPattern, hostTarget) {
            const pattern = hostPattern.toLowerCase().replace(/\.$/, "");
            const target = hostTarget.toLowerCase().replace(/\.$/, "");
            if (!pattern || !target) return false;
            if (!pattern.includes("*")) {
                return pattern === target;
            }
            const pLabels = pattern.split(".");
            const tLabels = target.split(".");
            if (pLabels.length !== tLabels.length || pLabels.length < 3) {
                return false;
            }
            // RFC 6125 section 6.4.3: wildcard allowed only as entire leftmost label.
            if (pLabels[0] !== "*") {
                return false;
            }
            for (let i = 1; i < pLabels.length; i++) {
                if (pLabels[i].includes("*") || pLabels[i] !== tLabels[i]) {
                    return false;
                }
            }
            return tLabels[0].length > 0;
        }

        function checkServerIdentityFn(hostname, cert) {
            if (typeof hostname !== "string" || hostname.includes("\0") || !cert || typeof cert !== "object") {
                return makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", "Invalid certificate or hostname");
            }
            const isIpAddr = netMod.isIP(hostname) !== 0;
            const dnsNames = [];
            const ipAddrs = [];
            const hasSan = typeof cert.subjectaltname === "string" && cert.subjectaltname.length > 0;

            if (hasSan) {
                const parts = cert.subjectaltname.split(",");
                for (let i = 0; i < parts.length; i++) {
                    const entry = parts[i].trim();
                    if (entry.includes("\0")) continue;
                    if (entry.startsWith("DNS:")) {
                        dnsNames.push(entry.slice(4).trim());
                    } else if (entry.startsWith("IP Address:")) {
                        ipAddrs.push(entry.slice(11).trim().toLowerCase());
                    }
                }
            }

            if (isIpAddr) {
                const targetIp = hostname.toLowerCase();
                for (let i = 0; i < ipAddrs.length; i++) {
                    if (ipAddrs[i] === targetIp) return undefined;
                }
                const err = makeNodeError(
                    makeError,
                    "ERR_TLS_CERT_ALTNAME_INVALID",
                    `Hostname/IP does not match certificate's altnames: IP: ${hostname} is not in the cert's list`,
                );
                err.host = hostname;
                err.cert = cert;
                return err;
            }

            if (hasSan) {
                for (let i = 0; i < dnsNames.length; i++) {
                    if (matchRfc6125Hostname(dnsNames[i], hostname)) return undefined;
                }
            } else if (cert.subject && typeof cert.subject.CN === "string" && !cert.subject.CN.includes("\0")) {
                if (matchRfc6125Hostname(cert.subject.CN, hostname)) return undefined;
            }

            const err = makeNodeError(
                makeError,
                "ERR_TLS_CERT_ALTNAME_INVALID",
                `Hostname/IP does not match certificate's altnames: Host: ${hostname} is not in the cert's altnames`,
            );
            err.host = hostname;
            err.cert = cert;
            return err;
        }

        class TLSSocket extends Duplex {
            constructor(socketOrOpts, options) {
                let opts = {};
                let baseSocket = null;
                if (socketOrOpts instanceof netMod.Socket) {
                    baseSocket = socketOrOpts;
                    opts = options && typeof options === "object" ? options : {};
                } else if (socketOrOpts && typeof socketOrOpts === "object") {
                    opts = socketOrOpts;
                }
                super(opts);
                this._baseSocket = baseSocket;
                this._tlsId = ownOpt(opts, "_tlsId") ?? null;
                this._options = opts;
                this.encrypted = true;
                this.authorized = this._tlsId !== null;
                this.authorizationError = null;
                this.alpnProtocol = false;
                this.servername = ownOpt(opts, "servername") ?? undefined;
                this.connecting = false;
                this.bytesRead = 0;
                this.bytesWritten = 0;
                this._readingLoopActive = false;
                this._readingPaused = false;
                this._connectWaiters = [];
                this._refreshMetadata();
            }

            _refreshMetadata() {
                if (this._tlsId === null) return;
                if (typeof host.tlsGetAlpnProtocol === "function") {
                    this.alpnProtocol = host.tlsGetAlpnProtocol(this._tlsId) || false;
                }
                if (typeof host.tlsSocketAddress === "function") {
                    const addr = host.tlsSocketAddress(this._tlsId);
                    if (addr && typeof addr === "object") {
                        this.localAddress = addr.localAddress;
                        this.localPort = addr.localPort;
                        this.localFamily = addr.localFamily;
                        this.remoteAddress = addr.remoteAddress;
                        this.remotePort = addr.remotePort;
                        this.remoteFamily = addr.remoteFamily;
                    }
                }
            }

            getPeerCertificate(_detailed) {
                if (this._tlsId === null || typeof host.tlsGetPeerCertificate !== "function") {
                    return {};
                }
                return host.tlsGetPeerCertificate(this._tlsId) || {};
            }

            getProtocol() {
                if (this._tlsId === null || typeof host.tlsGetProtocol !== "function") {
                    return null;
                }
                return host.tlsGetProtocol(this._tlsId) || null;
            }

            address() {
                return {
                    port: this.localPort,
                    family: this.localFamily,
                    address: this.localAddress,
                };
            }

            _connectTls(hostName, port, options, cb) {
                if (cb) this.once("secureConnect", cb);
                this.connecting = true;
                const servernameOpt = ownOpt(options, "servername");
                const checkFn = ownOpt(options, "checkServerIdentity");
                const tlsOpts = {
                    servername: servernameOpt ?? (netMod.isIP(hostName) === 0 ? hostName : undefined),
                    rejectUnauthorized: ownOpt(options, "rejectUnauthorized") !== false,
                    ca: tlsMaterial(ownOpt(options, "ca"), 128),
                    cert: tlsMaterial(ownOpt(options, "cert"), 128),
                    key: tlsMaterial(ownOpt(options, "key")),
                    ALPNProtocols: tlsMaterial(ownOpt(options, "ALPNProtocols"), 32767),
                    minVersion: ownOpt(options, "minVersion"),
                    maxVersion: ownOpt(options, "maxVersion"),
                    ciphers: ownOpt(options, "ciphers"),
                };
                const base = this._baseSocket;
                const upgrading = base && base._socketId !== null && typeof host.tlsUpgrade === "function";
                if (upgrading) base._tlsTransferring = true;
                const promise = upgrading ? host.tlsUpgrade(base._socketId, tlsOpts) : host.tlsConnect(hostName, port, tlsOpts);

                promise.then(
                    (tlsId) => {
                        if (upgrading) base._socketId = null;
                        if (this.destroyed) {
                            host.tlsClose(tlsId);
                            return;
                        }
                        this._tlsId = tlsId;
                        if (this._unrefed) host.netSocketUnref?.(tlsId);
                        this.connecting = false;
                        this.authorized = true;
                        this._refreshMetadata();
                        if (typeof checkFn === "function" && tlsOpts.servername) {
                            const err = checkFn(tlsOpts.servername, this.getPeerCertificate(true));
                            if (err) {
                                this.authorized = false;
                                this.authorizationError = err.code || err.message;
                                if (tlsOpts.rejectUnauthorized) {
                                    this.destroy(err);
                                    return;
                                }
                            }
                        }
                        const waiters = this._connectWaiters.splice(0);
                        for (let i = 0; i < waiters.length; i++) {
                            waiters[i](null);
                        }
                        this.emit("connect");
                        this.emit("secureConnect");
                        this._startReadLoop();
                    },
                    (err) => {
                        if (upgrading) {
                            base._tlsTransferring = false;
                            base._startReadLoop();
                        }
                        this.connecting = false;
                        const waiters = this._connectWaiters.splice(0);
                        for (let i = 0; i < waiters.length; i++) {
                            waiters[i](err);
                        }
                        this.destroy(err);
                    },
                );
            }

            _startReadLoop() {
                if (this._readingLoopActive || this._tlsId === null || this.destroyed) return;
                this._readingLoopActive = true;
                this._readingPaused = false;
                const pump = () => {
                    if (this.destroyed || this._tlsId === null || this._readingPaused) {
                        this._readingLoopActive = false;
                        return;
                    }
                    host.tlsRead(this._tlsId).then(
                        (chunk) => {
                            if (this.destroyed) {
                                this._readingLoopActive = false;
                                return;
                            }
                            if (chunk === null) {
                                this._readingLoopActive = false;
                                socketReadableEof(this);
                                return;
                            }
                            if (chunk.length > 0) {
                                this.bytesRead += chunk.length;
                                if (!this.push(toBuffer(chunk))) {
                                    this._readingPaused = true;
                                    this._readingLoopActive = false;
                                    return;
                                }
                            }
                            pump();
                        },
                        (err) => {
                            this._readingLoopActive = false;
                            if (!this.destroyed) this.destroy(err);
                        },
                    );
                };
                pump();
            }

            _read() {
                if (this._tlsId !== null && !this._readingLoopActive && !this.destroyed) {
                    this._startReadLoop();
                }
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                const doWrite = () => {
                    if (this.destroyed || this._tlsId === null) {
                        callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot write after stream destroyed"));
                        return;
                    }
                    if (bytes.length === 0) {
                        callback();
                        return;
                    }
                    host.tlsWrite(this._tlsId, bytes).then(
                        () => {
                            this.bytesWritten += bytes.length;
                            callback();
                        },
                        (err) => callback(err),
                    );
                };
                if (this._tlsId === null && this.connecting) {
                    this._connectWaiters.push((err) => (err ? callback(err) : doWrite()));
                } else {
                    doWrite();
                }
            }

            _final(callback) {
                const doEnd = () => {
                    if (this._tlsId === null || this.destroyed || typeof host.tlsEnd !== "function") {
                        callback();
                        return;
                    }
                    bootPromiseResolve(host.tlsEnd(this._tlsId)).then(
                        () => callback(),
                        (err) => callback(err),
                    );
                };
                if (this._tlsId === null && this.connecting) {
                    this._connectWaiters.push((err) => (err ? callback(err) : doEnd()));
                } else {
                    doEnd();
                }
            }

            _destroy(err, callback) {
                const id = this._tlsId;
                this._tlsId = null;
                this.connecting = false;
                if (id !== null) {
                    try {
                        host.tlsClose(id);
                    } catch {
                        // Ignore close errors.
                    }
                }
                callback(err);
            }

            setTimeout(timeout, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
                this.timeout = timeout || 0;
                return this;
            }

            setNoDelay(on = true) {
                if (host.tlsAcceptsByteViews === true && this._tlsId !== null) {
                    host.netSocketSetNoDelay(this._tlsId, Boolean(on));
                }
                return this;
            }
            setKeepAlive() { return this; }
            ref() {
                this._unrefed = false;
                if (host.tlsAcceptsByteViews === true && this._tlsId !== null) host.netSocketRef(this._tlsId);
                return this;
            }
            unref() {
                this._unrefed = true;
                if (host.tlsAcceptsByteViews === true && this._tlsId !== null) host.netSocketUnref(this._tlsId);
                return this;
            }
        }

        class TlsServer extends EventEmitter {
            constructor(options, secureConnectionListener) {
                super();
                let opts = {};
                let listener = secureConnectionListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                if (typeof listener === "function") {
                    this.on("secureConnection", listener);
                }
                this._options = opts;
                this._serverId = null;
                this._listening = false;
                this._closing = false;
                this._connections = new Set();
            }

            get listening() {
                return this._listening;
            }

            listen(portOrOpts, hostOrCb, backlogOrCb, maybeCb) {
                let port = 0;
                let bindHost = "0.0.0.0";
                let backlog = 511;
                let cb = null;
                let ipv6Only;
                if (portOrOpts && typeof portOrOpts === "object") {
                    port = Number(ownOpt(portOrOpts, "port") ?? 0);
                    bindHost = String(ownOpt(portOrOpts, "host") ?? "0.0.0.0");
                    backlog = Number(ownOpt(portOrOpts, "backlog") ?? 511);
                    ipv6Only = ownOpt(portOrOpts, "ipv6Only");
                    if (typeof hostOrCb === "function") cb = hostOrCb;
                } else {
                    if (portOrOpts !== undefined) port = Number(portOrOpts);
                    if (typeof hostOrCb === "string") {
                        bindHost = hostOrCb;
                        if (typeof backlogOrCb === "number") {
                            backlog = backlogOrCb;
                            if (typeof maybeCb === "function") cb = maybeCb;
                        } else if (typeof backlogOrCb === "function") {
                            cb = backlogOrCb;
                        }
                    } else if (typeof hostOrCb === "function") {
                        cb = hostOrCb;
                    }
                }
                if (cb) this.once("listening", cb);
                this._closing = false;
                const listenToken = this._listenToken = {};
                host.tlsListen(bindHost, port, backlog, {
                    key: tlsMaterial(ownOpt(this._options, "key")),
                    cert: tlsMaterial(ownOpt(this._options, "cert"), 128),
                    ca: tlsMaterial(ownOpt(this._options, "ca"), 128),
                    passphrase: ownOpt(this._options, "passphrase"),
                    ciphers: ownOpt(this._options, "ciphers"),
                    ipv6Only,
                    ALPNProtocols: tlsMaterial(ownOpt(this._options, "ALPNProtocols"), 32767),
                    minVersion: ownOpt(this._options, "minVersion"),
                    maxVersion: ownOpt(this._options, "maxVersion"),
                    requestCert: Boolean(ownOpt(this._options, "requestCert")),
                    rejectUnauthorized: ownOpt(this._options, "rejectUnauthorized") !== false,
                }).then(
                    (serverId) => {
                        if (this._listenToken !== listenToken || this._closing) {
                            host.tlsServerClose(serverId);
                            return;
                        }
                        this._serverId = serverId;
                        if (this._unrefed && host.tlsAcceptsByteViews === true) host.netServerUnref(serverId);
                        this._listening = true;
                        this.emit("listening");
                        this._acceptLoop();
                    },
                    (err) => {
                        if (this._listenToken !== listenToken || this._closing) return;
                        this._listening = false;
                        this.emit("error", err);
                    },
                );
                return this;
            }

            _acceptLoop() {
                if (this._serverId === null || this._closing) return;
                const serverId = this._serverId;
                host.tlsAccept(serverId).then(
                    (tlsId) => {
                        if (tlsId === null || this._closing || this._serverId !== serverId) {
                            if (tlsId !== null) host.tlsClose(tlsId);
                            this._maybeEmitClose();
                            return;
                        }
                        const sock = new TLSSocket({ _tlsId: tlsId });
                        if (ownOpt(this._options, "requestCert")) {
                            const peer = sock.getPeerCertificate();
                            if (!peer || !peer.fingerprint256) {
                                sock.authorized = false;
                                sock.authorizationError = "UNABLE_TO_VERIFY_LEAF_SIGNATURE";
                            }
                        }
                        this._connections.add(sock);
                        sock.once("close", () => {
                            this._connections.delete(sock);
                            this._maybeEmitClose();
                        });
                        this.emit("secureConnection", sock);
                        sock._startReadLoop();
                        this._acceptLoop();
                    },
                    (err) => {
                        if (!this._closing && this._serverId === serverId) {
                            if (
                                err
                                && typeof err.code === "string"
                                && (err.code.startsWith("ERR_TLS_") || err.code === "ETIMEDOUT")
                            ) {
                                this.emit("tlsClientError", err, null);
                                this._acceptLoop();
                                return;
                            }
                            this.emit("tlsClientError", err, null);
                            this._acceptLoop();
                            return;
                        }
                        this._maybeEmitClose();
                    },
                );
            }

            _maybeEmitClose() {
                if (this._closing && this._connections.size === 0 && this._serverId === null) {
                    this.emit("close");
                }
            }

            address() {
                if (this._serverId === null || typeof host.tlsServerAddress !== "function") return null;
                return host.tlsServerAddress(this._serverId);
            }

            ref() {
                this._unrefed = false;
                if (host.tlsAcceptsByteViews === true && this._serverId !== null) host.netServerRef(this._serverId);
                return this;
            }

            unref() {
                this._unrefed = true;
                if (host.tlsAcceptsByteViews === true && this._serverId !== null) host.netServerUnref(this._serverId);
                return this;
            }

            close(cb) {
                if (typeof cb === "function") this.once("close", cb);
                if (this._closing) return this;
                this._closing = true;
                this._listening = false;
                const id = this._serverId;
                this._serverId = null;
                if (id !== null) {
                    try {
                        host.tlsServerClose(id);
                    } catch {
                        // Ignore close errors.
                    }
                }
                this._maybeEmitClose();
                return this;
            }
        }

        function tlsConnectFn(portOrOpts, hostOrOpts, maybeOptsOrCb, maybeCb) {
            let options = {};
            let cb = null;
            if (portOrOpts && typeof portOrOpts === "object") {
                options = { ...portOrOpts };
                if (typeof hostOrOpts === "function") cb = hostOrOpts;
            } else {
                options.port = Number(portOrOpts);
                if (typeof hostOrOpts === "string") {
                    options.host = hostOrOpts;
                    if (typeof maybeOptsOrCb === "function") cb = maybeOptsOrCb;
                    else if (maybeOptsOrCb && typeof maybeOptsOrCb === "object") {
                        options = { ...maybeOptsOrCb, ...options };
                        if (typeof maybeCb === "function") cb = maybeCb;
                    }
                } else if (hostOrOpts && typeof hostOrOpts === "object") {
                    options = { ...hostOrOpts, ...options };
                    if (typeof maybeOptsOrCb === "function") cb = maybeOptsOrCb;
                } else if (typeof hostOrOpts === "function") {
                    cb = hostOrOpts;
                }
            }
            const sock = new TLSSocket(options.socket, options);
            const hostName = String(options.host ?? "localhost");
            const port = Number(options.port ?? 443);
            sock._connectTls(hostName, port, options, cb);
            return sock;
        }

        function tlsCreateServerFn(options, secureConnectionListener) {
            return new TlsServer(options, secureConnectionListener);
        }

        tlsMod = Object.freeze({
            DEFAULT_CIPHERS,
            DEFAULT_ECDH_CURVE,
            DEFAULT_MAX_VERSION,
            DEFAULT_MIN_VERSION,
            Server: TlsServer,
            TLSSocket,
            checkServerIdentity: checkServerIdentityFn,
            connect: tlsConnectFn,
            createSecureContext: createSecureContextFn,
            createServer: tlsCreateServerFn,
            getCiphers: getCiphersFn,
            rootCertificates,
        });
    }
