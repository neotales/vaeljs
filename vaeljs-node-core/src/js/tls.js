    // -------------------------------------------------------------------------
    // node:tls
    // -------------------------------------------------------------------------
    let tlsMod = null;
    const tlsHttp1Only = Symbol();
    // Private brand for genuine TLSSocket instances. Public mutable flags like
    // `socket.encrypted` can be forged, so protocol checks use this WeakSet
    // with captured intrinsic methods, so mutating `WeakSet.prototype.has` or
    // `.add` cannot forge TLS socket identity.
    const tlsSocketInstances = new WeakSet();
    const tlsBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
    const tlsWeakSetAdd = fnCallBind(
        tlsBootProtos && typeof tlsBootProtos.weakSetAdd === "function"
            ? tlsBootProtos.weakSetAdd
            : WeakSet.prototype.add,
    );
    const tlsWeakSetHas = fnCallBind(
        tlsBootProtos && typeof tlsBootProtos.weakSetHas === "function"
            ? tlsBootProtos.weakSetHas
            : WeakSet.prototype.has,
    );
    function isGenuineTlsSocket(socket) {
        return socket !== null && typeof socket === "object" && tlsWeakSetHas(tlsSocketInstances, socket);
    }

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

        function readTlsAuthorization(tlsId) {
            if (tlsId === null || typeof host.tlsGetAuthorized !== "function") {
                return { authorized: false, authorizationError: null };
            }
            const info = host.tlsGetAuthorized(tlsId);
            if (info && typeof info === "object") {
                return {
                    authorized: info.authorized === true,
                    authorizationError: typeof info.authorizationError === "string"
                        ? info.authorizationError
                        : null,
                };
            }
            return { authorized: info === true, authorizationError: null };
        }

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
                baseSocket ??= ownOpt(opts, "socket") ?? null;
                if (baseSocket !== null && !(baseSocket instanceof netMod.Socket)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "socket must be a net.Socket");
                }
                super(opts);
                tlsWeakSetAdd(tlsSocketInstances, this);
                this._baseSocket = baseSocket;
                this._tlsId = ownOpt(opts, "_tlsId") ?? null;
                this._options = opts;
                this.encrypted = true;
                const initialAuth = readTlsAuthorization(this._tlsId);
                this.authorized = initialAuth.authorized;
                this.authorizationError = initialAuth.authorizationError;
                this.alpnProtocol = false;
                this.servername = ownOpt(opts, "servername") ?? undefined;
                this.connecting = false;
                this.bytesRead = 0;
                this.bytesWritten = 0;
                this.timeout = 0;
                this._timeoutTimer = null;
                this._readingLoopActive = false;
                this._readingPaused = false;
                this._connectWaiters = [];
                this._unrefed = Boolean(baseSocket?._unrefed);
                this._refreshMetadata();
                if (baseSocket !== null) this._connectTls(opts);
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

            _connectTls(options) {
                this.connecting = true;
                const base = this._baseSocket;
                const explicitHost = ownOpt(options, "host");
                const hostName = explicitHost == null ? (base ? undefined : "localhost") : String(explicitHost);
                const servernameOpt = ownOpt(options, "servername");
                const identity = servernameOpt || hostName;
                const checkFn = ownOpt(options, "checkServerIdentity");
                const tlsOpts = {
                    servername: servernameOpt ?? (hostName && netMod.isIP(hostName) === 0 ? hostName : undefined),
                    peerIdentity: identity,
                    rejectUnauthorized: ownOpt(options, "rejectUnauthorized") !== false,
                    ca: tlsMaterial(ownOpt(options, "ca"), 128),
                    cert: tlsMaterial(ownOpt(options, "cert"), 128),
                    key: tlsMaterial(ownOpt(options, "key")),
                    ALPNProtocols: tlsMaterial(ownOpt(options, "ALPNProtocols"), 32767),
                    minVersion: ownOpt(options, "minVersion"),
                    maxVersion: ownOpt(options, "maxVersion"),
                    ciphers: ownOpt(options, "ciphers"),
                    localAddress: ownOpt(options, "localAddress"),
                    localPort: ownOpt(options, "localPort"),
                };

                const failed = (err) => {
                    if (!this.destroyed) this.destroy(err);
                };
                const closed = () => makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Base socket is closed");
                const detach = () => {
                    base._socketId = null;
                    base.destroy();
                };
                const start = () => {
                    let id = null;
                    let promise;
                    try {
                        if (base) {
                            id = base._socketId;
                            if (base.destroyed || id === null) throw closed();
                            if (typeof host.tlsUpgrade !== "function") {
                                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "TLS upgrade is unavailable");
                            }
                            promise = host.tlsUpgrade(id, tlsOpts);
                        } else {
                            promise = host.tlsConnect(hostName, Number(ownOpt(options, "port") ?? 443), tlsOpts);
                        }
                    } catch (err) {
                        promise = bootPromiseReject(err);
                    }
                    promise.then(
                        (tlsId) => {
                            if (base) detach();
                            if (this.destroyed) {
                                host.tlsClose(tlsId);
                                return;
                            }
                            this._tlsId = tlsId;
                            this._applyRef();
                            const auth = readTlsAuthorization(tlsId);
                            this.authorized = auth.authorized;
                            this.authorizationError = auth.authorizationError;
                            this._refreshMetadata();
                            try {
                                if (options[tlsHttp1Only] && this.alpnProtocol && this.alpnProtocol !== "http/1.1") {
                                    throw makeNodeError(makeError, "ERR_TLS_ALPN_PROTOCOL", "HTTPS requires HTTP/1.1");
                                }
                                if (typeof checkFn === "function") {
                                    let checkFailure = null;
                                    try {
                                        const result = checkFn(identity ?? this.remoteAddress, this.getPeerCertificate(true));
                                        if (result) {
                                            checkFailure = typeof result === "object"
                                                ? result
                                                : makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", String(result));
                                        }
                                    } catch (err) {
                                        checkFailure = err && typeof err === "object"
                                            ? err
                                            : makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", String(err));
                                    }
                                    if (checkFailure !== null) {
                                        this.authorized = false;
                                        this.authorizationError = checkFailure.code
                                            || checkFailure.message
                                            || "ERR_TLS_CERT_ALTNAME_INVALID";
                                        if (tlsOpts.rejectUnauthorized) throw checkFailure;
                                    }
                                }
                            } catch (err) {
                                failed(err);
                                return;
                            }
                            this.connecting = false;
                            const waiters = this._connectWaiters.splice(0);
                            for (let i = 0; i < waiters.length; i++) waiters[i](null);
                            this.emit("connect");
                            this.emit("secureConnect");
                            this._startReadLoop();
                        },
                        (err) => {
                            if (base) {
                                // Native admission withdraws the TCP capability
                                // before it starts the handshake. Only a refusal
                                // that leaves that capability can resume reads.
                                if (id !== null && !host.netSocketAddress(id)) detach();
                                else {
                                    base._tlsTransferring = false;
                                    base._startReadLoop();
                                }
                            }
                            failed(err);
                        },
                    );
                };

                if (base) {
                    if (base._tlsTransferring) {
                        scheduleMicrotask(() => failed(makeNodeError(makeError, "EBUSY", "Base socket is already transferring")));
                        return;
                    }
                    base._tlsTransferring = true;
                    if (base.connecting && !base.destroyed) {
                        const connected = () => { cleanup(); start(); };
                        const refused = (err) => { cancel(); failed(err); };
                        const onClose = () => refused(closed());
                        const cleanup = () => {
                            base.removeListener("connect", connected);
                            base.removeListener("error", refused);
                            base.removeListener("close", onClose);
                            this._cancelBaseWait = null;
                        };
                        const cancel = () => { cleanup(); base._tlsTransferring = false; };
                        this._cancelBaseWait = cancel;
                        base.prependOnceListener("connect", connected);
                        base.once("error", refused);
                        base.once("close", onClose);
                        return;
                    }
                }
                start();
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
                            this._resetSocketTimeout();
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
                            this._resetSocketTimeout();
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
                this._cancelBaseWait?.();
                this._clearSocketTimeout();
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
                const waiters = this._connectWaiters.splice(0);
                for (let i = 0; i < waiters.length; i++) {
                    waiters[i](err ?? makeNodeError(makeError, "ERR_STREAM_DESTROYED", "TLS socket is closed"));
                }
                callback(err);
            }

            _clearSocketTimeout() {
                if (this._timeoutTimer !== null && timersMod !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
            }

            _resetSocketTimeout() {
                this._clearSocketTimeout();
                if (this.timeout > 0 && !this.destroyed && timersMod !== null) {
                    this._timeoutTimer = timersMod.setTimeout(() => {
                        this._timeoutTimer = null;
                        this.emit("timeout");
                    }, this.timeout);
                    if (typeof this._timeoutTimer.unref === "function") {
                        this._timeoutTimer.unref();
                    }
                }
            }

            setTimeout(timeout, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
                this.timeout = typeof timeout === "number" && timeout > 0 ? timeout : 0;
                this._resetSocketTimeout();
                return this;
            }

            setNoDelay(on = true) {
                if (host.tlsAcceptsByteViews === true && this._tlsId !== null) {
                    host.netSocketSetNoDelay(this._tlsId, Boolean(on));
                }
                return this;
            }
            setKeepAlive() { return this; }
            _applyRef() {
                if (this._tlsId !== null) host.tlsSocketSetRef?.(this._tlsId, !this._unrefed);
            }
            ref() {
                this._unrefed = false;
                this._applyRef();
                return this;
            }
            unref() {
                this._unrefed = true;
                this._applyRef();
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
                this._listenToken = {};
                this._connections = new Set();
                const maxConnections = ownOpt(opts, "maxConnections");
                this.maxConnections = maxConnections === undefined || maxConnections === null
                    ? 512
                    : Number(maxConnections);
                this.timeout = 0;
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
                const listenToken = this._listenToken = { callback: cb };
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
                        host.tlsServerSetRef?.(serverId, !this._unrefed);
                        this._listening = true;
                        listenToken.callback = null;
                        this.emit("listening");
                        this._acceptLoop(listenToken);
                    },
                    (err) => {
                        if (this._listenToken !== listenToken || this._closing) return;
                        this._listening = false;
                        if (listenToken.callback) this.removeListener("listening", listenToken.callback);
                        listenToken.callback = null;
                        this.emit("error", err);
                    },
                );
                return this;
            }

            _acceptLoop(listenToken) {
                if (this._listenToken !== listenToken || this._serverId === null || this._closing) return;
                const serverId = this._serverId;
                host.tlsAccept(serverId).then(
                    (tlsId) => {
                        if (tlsId === null || this._closing || this._listenToken !== listenToken) {
                            if (tlsId !== null) host.tlsClose(tlsId);
                            this._maybeEmitClose(listenToken);
                            return;
                        }
                        if (this.maxConnections !== undefined && this.maxConnections !== null
                            && this._connections.size >= this.maxConnections) {
                            host.tlsClose(tlsId);
                            this._acceptLoop(listenToken);
                            return;
                        }
                        const sock = new TLSSocket({ _tlsId: tlsId });
                        if (this.timeout > 0) sock.setTimeout(this.timeout);
                        this._connections.add(sock);
                        sock.once("close", () => {
                            this._connections.delete(sock);
                            this._maybeEmitClose();
                        });
                        try {
                            this.emit("secureConnection", sock);
                        } finally {
                            sock._startReadLoop();
                            this._acceptLoop(listenToken);
                        }
                    },
                    (err) => {
                        if (!this._closing && this._listenToken === listenToken) {
                            if (err && (err.code === "EMFILE" || err.code === "ENFILE" || err.code === "ERR_NET_CAPACITY")) {
                                this._acceptLoop(listenToken);
                                return;
                            }
                            this.emit("tlsClientError", err, null);
                            this._acceptLoop(listenToken);
                            return;
                        }
                        this._maybeEmitClose(listenToken);
                    },
                );
            }

            _maybeEmitClose(token = this._listenToken) {
                if (token === this._listenToken && !token.closed && this._closing
                    && this._connections.size === 0 && this._serverId === null) {
                    token.closed = true;
                    this.emit("close");
                }
            }

            address() {
                if (this._serverId === null || typeof host.tlsServerAddress !== "function") return null;
                return host.tlsServerAddress(this._serverId);
            }

            ref() {
                this._unrefed = false;
                if (this._serverId !== null) host.tlsServerSetRef?.(this._serverId, true);
                return this;
            }

            unref() {
                this._unrefed = true;
                if (this._serverId !== null) host.tlsServerSetRef?.(this._serverId, false);
                return this;
            }

            close(cb) {
                const token = this._listenToken;
                if (token.closed) {
                    if (typeof cb === "function") scheduleMicrotask(() => {
                        cb(makeNodeError(makeError, "ERR_SERVER_NOT_RUNNING", "Server is not running"));
                    });
                    return this;
                }
                if (typeof cb === "function") this.once("close", cb);
                if (this._closing) return this;
                this._closing = true;
                this._listening = false;
                if (token.callback) this.removeListener("listening", token.callback);
                token.callback = null;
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
            const sock = new TLSSocket(options);
            if (cb) sock.once("secureConnect", cb);
            if (sock._baseSocket === null) sock._connectTls(options);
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
