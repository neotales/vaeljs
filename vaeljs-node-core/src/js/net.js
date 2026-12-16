    // -------------------------------------------------------------------------
    // node:net
    // -------------------------------------------------------------------------
    let netMod = null;

    if (typeof host.netTcpConnect === "function") {
        let defaultAutoSelectFamily = true;
        let defaultAutoSelectFamilyAttemptTimeout = 250;
        // Socket IDs stay below 0x80000000; pending-dial cancel tokens use the
        // disjoint high-bit namespace so the two can never collide.
        const CONNECT_TOKEN_MIN = 0x80000000;
        const CONNECT_TOKEN_MAX = 0xffffffff;
        let nextConnectToken = CONNECT_TOKEN_MIN;
        // Native TCP/TLS/HTTP(S) servers cap concurrent connections by default.
        // Configure per server with `createServer({ maxConnections })` or
        // `listen({ maxConnections })`.
        const DEFAULT_MAX_SERVER_CONNECTIONS = 512;

        function isIPFn(input) {
            if (typeof input !== "string") return 0;
            return host.netIsIP(input);
        }

        function isIPv4Fn(input) {
            return isIPFn(input) === 4;
        }

        function isIPv6Fn(input) {
            return isIPFn(input) === 6;
        }

        function getDefaultAutoSelectFamilyFn() {
            return defaultAutoSelectFamily;
        }

        function setDefaultAutoSelectFamilyFn(value) {
            if (typeof value !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "value must be a boolean");
            }
            defaultAutoSelectFamily = value;
        }

        function getDefaultAutoSelectFamilyAttemptTimeoutFn() {
            return defaultAutoSelectFamilyAttemptTimeout;
        }

        function setDefaultAutoSelectFamilyAttemptTimeoutFn(value) {
            if (typeof value !== "number" || !numberIsInteger(value) || value < 1) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "timeout must be a positive integer");
            }
            defaultAutoSelectFamilyAttemptTimeout = value < 10 ? 10 : value;
        }

        class SocketAddress {
            constructor(options = {}) {
                if (options !== null && typeof options !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                }
                const opts = options || {};
                const family = ownOpt(opts, "family") !== undefined ? String(opts.family).toLowerCase() : "ipv4";
                if (family !== "ipv4" && family !== "ipv6") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "family must be 'ipv4' or 'ipv6'");
                }
                const address = ownOpt(opts, "address") !== undefined
                    ? String(opts.address)
                    : (family === "ipv4" ? "127.0.0.1" : "::");
                const expectedVer = family === "ipv4" ? 4 : 6;
                if (isIPFn(address) !== expectedVer) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ADDRESS", `Invalid ${family} address`);
                }
                const port = ownOpt(opts, "port") !== undefined ? Number(opts.port) : 0;
                if (!numberIsInteger(port) || port < 0 || port > 65535) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "port must be in 0..=65535");
                }
                const flowlabel = ownOpt(opts, "flowlabel") !== undefined ? Number(opts.flowlabel) : 0;
                if (!numberIsInteger(flowlabel) || flowlabel < 0 || flowlabel > 0xfffff) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "flowlabel must be in 0..=0xfffff");
                }
                this.address = address;
                this.family = family;
                this.port = port;
                this.flowlabel = family === "ipv6" ? flowlabel : 0;
            }

            static parse(input) {
                if (typeof input !== "string" || input.length === 0) return undefined;
                if (input.startsWith("[")) {
                    const closeIdx = input.indexOf("]");
                    if (closeIdx === -1) return undefined;
                    const addr = input.slice(1, closeIdx);
                    if (!isIPv6Fn(addr)) return undefined;
                    const rest = input.slice(closeIdx + 1);
                    if (rest === "") {
                        return new SocketAddress({ address: addr, family: "ipv6", port: 0 });
                    }
                    if (!rest.startsWith(":")) return undefined;
                    const port = Number(rest.slice(1));
                    if (!numberIsInteger(port) || port < 0 || port > 65535) return undefined;
                    return new SocketAddress({ address: addr, family: "ipv6", port });
                }
                if (isIPv6Fn(input)) {
                    return new SocketAddress({ address: input, family: "ipv6", port: 0 });
                }
                const colonIdx = input.lastIndexOf(":");
                if (colonIdx !== -1) {
                    const addr = input.slice(0, colonIdx);
                    const port = Number(input.slice(colonIdx + 1));
                    if (isIPv4Fn(addr) && numberIsInteger(port) && port >= 0 && port <= 65535) {
                        return new SocketAddress({ address: addr, family: "ipv4", port });
                    }
                    return undefined;
                }
                if (isIPv4Fn(input)) {
                    return new SocketAddress({ address: input, family: "ipv4", port: 0 });
                }
                return undefined;
            }

            toJSON() {
                return {
                    address: this.address,
                    family: this.family,
                    flowlabel: this.flowlabel,
                    port: this.port,
                };
            }
        }

        function normalizeBlockListIp(addressOrObj, type) {
            if (addressOrObj instanceof SocketAddress) {
                return { address: addressOrObj.address, family: addressOrObj.family };
            }
            const addr = assertString(addressOrObj, "address");
            const ver = isIPFn(addr);
            if (ver === 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ADDRESS", "Invalid IP address");
            }
            const actualFamily = ver === 4 ? "ipv4" : "ipv6";
            if (type !== undefined) {
                const fam = String(type).toLowerCase();
                if (fam !== "ipv4" && fam !== "ipv6") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "type must be 'ipv4' or 'ipv6'");
                }
                if (fam !== actualFamily) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ADDRESS", `Address is not ${fam}`);
                }
            }
            return { address: addr, family: actualFamily };
        }

        class BlockList {
            constructor() {
                this._rules = [];
            }

            static isBlockList(value) {
                return value instanceof BlockList;
            }

            addAddress(address, type) {
                const parsed = normalizeBlockListIp(address, type);
                const prefix = parsed.family === "ipv4" ? 32 : 128;
                this._rules.push({
                    kind: "address",
                    family: parsed.family,
                    address: parsed.address,
                    prefix,
                    label: `Address: ${parsed.family === "ipv4" ? "IPv4" : "IPv6"} ${parsed.address}`,
                });
            }

            addSubnet(network, prefix, type) {
                const parsed = normalizeBlockListIp(network, type);
                const maxPrefix = parsed.family === "ipv4" ? 32 : 128;
                if (typeof prefix !== "number" || !numberIsInteger(prefix) || prefix < 0 || prefix > maxPrefix) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `prefix must be in 0..=${maxPrefix}`);
                }
                this._rules.push({
                    kind: "subnet",
                    family: parsed.family,
                    network: parsed.address,
                    prefix,
                    label: `Subnet: ${parsed.family === "ipv4" ? "IPv4" : "IPv6"} ${parsed.address}/${prefix}`,
                });
            }

            addRange(start, end, type) {
                const s = normalizeBlockListIp(start, type);
                const e = normalizeBlockListIp(end, s.family);
                // Validate ordering via host helper (throws if start > end).
                host.netIpInRange(s.address, s.address, e.address);
                this._rules.push({
                    kind: "range",
                    family: s.family,
                    start: s.address,
                    end: e.address,
                    label: `Range: ${s.family === "ipv4" ? "IPv4" : "IPv6"} ${s.address}-${e.address}`,
                });
            }

            check(address, type) {
                const parsed = normalizeBlockListIp(address, type);
                for (let i = 0; i < this._rules.length; i++) {
                    const rule = this._rules[i];
                    if (rule.kind === "address") {
                        if (host.netIpInSubnet(parsed.address, rule.address, rule.prefix)) return true;
                    } else if (rule.kind === "subnet") {
                        if (host.netIpInSubnet(parsed.address, rule.network, rule.prefix)) return true;
                    } else if (rule.kind === "range") {
                        if (host.netIpInRange(parsed.address, rule.start, rule.end)) return true;
                    }
                }
                return false;
            }

            get rules() {
                return this._rules.map((r) => r.label);
            }
        }

        function normalizeNetConnectArgs(portOrOpts, hostOrCb, maybeCb) {
            let options = {};
            let cb = null;
            if (portOrOpts && typeof portOrOpts === "object") {
                options = { ...portOrOpts };
                if (typeof hostOrCb === "function") cb = hostOrCb;
                else if (typeof maybeCb === "function") cb = maybeCb;
            } else if (typeof portOrOpts === "string") {
                const asNum = Number(portOrOpts);
                if (portOrOpts.trim() !== "" && numberIsInteger(asNum) && asNum >= 0 && asNum <= 65535) {
                    options.port = asNum;
                    if (typeof hostOrCb === "string") {
                        options.host = hostOrCb;
                        if (typeof maybeCb === "function") cb = maybeCb;
                    } else if (typeof hostOrCb === "function") {
                        cb = hostOrCb;
                    }
                } else {
                    options.path = portOrOpts;
                    if (typeof hostOrCb === "function") cb = hostOrCb;
                    else if (typeof maybeCb === "function") cb = maybeCb;
                }
            } else {
                options.port = portOrOpts;
                if (typeof hostOrCb === "string") {
                    options.host = hostOrCb;
                    if (typeof maybeCb === "function") cb = maybeCb;
                } else if (typeof hostOrCb === "function") {
                    cb = hostOrCb;
                }
            }
            return { options, cb };
        }

        class Socket extends Duplex {
            constructor(options) {
                const opts = options && typeof options === "object" ? options : {};
                // Node `net.Socket` defaults `allowHalfOpen` to false.
                super({ allowHalfOpen: false, ...opts });
                this._socketId = ownOpt(opts, "_socketId") ?? null;
                this.connecting = false;
                this.pending = this._socketId === null;
                this.bytesRead = 0;
                this.bytesWritten = 0;
                this.localAddress = undefined;
                this.localPort = undefined;
                this.localFamily = undefined;
                this.remoteAddress = undefined;
                this.remotePort = undefined;
                this.remoteFamily = undefined;
                this.timeout = 0;
                this._timeoutTimer = null;
                this._readingLoopActive = false;
                this._readingPaused = false;
                this._connectWaiters = [];
                this._connectToken = null;
                this._noDelay = ownOpt(opts, "noDelay");
                this._keepAlive = Boolean(ownOpt(opts, "keepAlive"));
                this._keepAliveInitialDelay = Number(ownOpt(opts, "keepAliveInitialDelay") || 0);

                if (this._socketId !== null) {
                    this.pending = false;
                    this._refreshAddresses();
                }
            }

            get readyState() {
                if (this.destroyed) return "closed";
                if (this.connecting) return "opening";
                if (!this.readable && !this.writable) return "closed";
                if (this.readable && !this.writable) return "readOnly";
                if (!this.readable && this.writable) return "writeOnly";
                return "open";
            }

            _refreshAddresses() {
                if (this._socketId === null || typeof host.netSocketAddress !== "function") return;
                const info = host.netSocketAddress(this._socketId);
                if (info && typeof info === "object") {
                    this.localAddress = info.localAddress;
                    this.localPort = info.localPort;
                    this.localFamily = info.localFamily;
                    this.remoteAddress = info.remoteAddress;
                    this.remotePort = info.remotePort;
                    this.remoteFamily = info.remoteFamily;
                }
            }

            address() {
                if (this.localAddress === undefined && this.localPort === undefined) {
                    this._refreshAddresses();
                }
                if (this.localAddress === undefined) return {};
                return {
                    port: this.localPort,
                    family: this.localFamily,
                    address: this.localAddress,
                };
            }

            connect(portOrOpts, hostOrCb, maybeCb) {
                const { options, cb } = normalizeNetConnectArgs(portOrOpts, hostOrCb, maybeCb);
                const requestedNoDelay = ownOpt(options, "noDelay");
                if (requestedNoDelay !== undefined) this._noDelay = requestedNoDelay;
                if (cb) this.once("connect", bindAsyncContinuation(cb));
                this.connecting = true;
                this.pending = false;
                const token = nextConnectToken;
                nextConnectToken = token >= CONNECT_TOKEN_MAX ? CONNECT_TOKEN_MIN : token + 1;
                if (token < CONNECT_TOKEN_MIN) {
                    throw makeNodeError(makeError, "ERR_INVALID_STATE", "Invalid pending connect token");
                }
                this._connectToken = token;

                const onConnected = (socketId) => {
                    this._connectToken = null;
                    if (this.destroyed) {
                        host.netSocketDestroy(socketId);
                        return;
                    }
                    this._socketId = socketId;
                    if (this._unrefed) host.netSocketUnref?.(socketId);
                    this.connecting = false;
                    this._refreshAddresses();
                    if (this._noDelay !== undefined) {
                        host.netSocketSetNoDelay(socketId, Boolean(this._noDelay));
                    }
                    if (this._keepAlive) {
                        host.netSocketSetKeepAlive(socketId, true, this._keepAliveInitialDelay);
                    }
                    const waiters = this._connectWaiters.splice(0);
                    for (let i = 0; i < waiters.length; i++) {
                        waiters[i](null);
                    }
                    this.emit("connect");
                    this.emit("ready");
                    this._startReadLoop();
                };

                const onFailed = (err) => {
                    this._connectToken = null;
                    this.connecting = false;
                    if (this.destroyed) return;
                    const waiters = this._connectWaiters.splice(0);
                    for (let i = 0; i < waiters.length; i++) {
                        waiters[i](err);
                    }
                    this.destroy(err);
                };

                if (typeof options.path === "string" && options.path.length > 0) {
                    host.netUnixConnect(options.path).then(bindAsyncContinuation(onConnected), bindAsyncContinuation(onFailed));
                } else {
                    const port = Number(options.port);
                    if (!numberIsInteger(port) || port < 1 || port > 65535) {
                        this._connectToken = null;
                        throw makeNodeError(makeRangeError, "ERR_SOCKET_BAD_PORT", "Port should be > 0 and < 65536");
                    }
                    const hostName = options.host !== undefined ? String(options.host) : "localhost";
                    const connectOpts = {
                        localAddress: options.localAddress,
                        localPort: options.localPort,
                        family: options.family,
                        autoSelectFamily: options.autoSelectFamily ?? defaultAutoSelectFamily,
                        autoSelectFamilyAttemptTimeout:
                            options.autoSelectFamilyAttemptTimeout ?? defaultAutoSelectFamilyAttemptTimeout,
                        cancelToken: token,
                    };
                    host.netTcpConnect(hostName, port, connectOpts).then(bindAsyncContinuation(onConnected), bindAsyncContinuation(onFailed));
                }
                return this;
            }

            _startReadLoop() {
                if (this._tlsTransferring || this._readingLoopActive || this._socketId === null || this.destroyed) return;
                this._readingLoopActive = true;
                this._readingPaused = false;
                const pump = () => {
                    if (this.destroyed || this._tlsTransferring || this._socketId === null || this._readingPaused) {
                        this._readingLoopActive = false;
                        return;
                    }
                    host.netSocketRead(this._socketId).then(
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
                                const more = this.push(toBuffer(chunk));
                                if (!more) {
                                    this._readingPaused = true;
                                    this._readingLoopActive = false;
                                    return;
                                }
                            }
                            pump();
                        },
                        (err) => {
                            this._readingLoopActive = false;
                            if (!this.destroyed) {
                                this.destroy(err);
                            }
                        },
                    );
                };
                pump();
            }

            _read() {
                if (this._socketId !== null && !this._readingLoopActive && !this.destroyed) {
                    this._startReadLoop();
                }
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                const doWrite = () => {
                    if (this.destroyed || this._socketId === null) {
                        callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed"));
                        return;
                    }
                    if (bytes.length === 0) {
                        callback();
                        return;
                    }
                    host.netSocketWrite(this._socketId, bytes).then(
                        () => {
                            this.bytesWritten += bytes.length;
                            this._resetSocketTimeout();
                            callback();
                        },
                        (err) => callback(err),
                    );
                };
                if (this._socketId === null && this.connecting) {
                    this._connectWaiters.push((err) => {
                        if (err) callback(err);
                        else doWrite();
                    });
                } else {
                    doWrite();
                }
            }

            _final(callback) {
                const doEnd = () => {
                    if (this._socketId === null || this.destroyed) {
                        callback();
                        return;
                    }
                    bootPromiseResolve(host.netSocketEnd(this._socketId)).then(
                        () => callback(),
                        (err) => callback(err),
                    );
                };
                if (this._socketId === null && this.connecting) {
                    this._connectWaiters.push((err) => {
                        if (err) callback(err);
                        else doEnd();
                    });
                } else {
                    doEnd();
                }
            }

            _destroy(err, callback) {
                this._clearSocketTimeout();
                const id = this._socketId;
                const token = this._connectToken;
                this._socketId = null;
                this._connectToken = null;
                if (this.connecting && token !== null) {
                    try {
                        host.netSocketDestroy(token);
                    } catch {
                        // Ignore cancellation errors on destroy.
                    }
                }
                this.connecting = false;
                if (id !== null) {
                    try {
                        host.netSocketDestroy(id);
                    } catch {
                        // Ignore cleanup errors on destroy.
                    }
                }
                const waiters = this._connectWaiters.splice(0);
                const destroyErr = err ?? makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket was destroyed");
                for (let i = 0; i < waiters.length; i++) {
                    waiters[i](destroyErr);
                }
                callback(err);
            }

            setNoDelay(noDelay = true) {
                this._noDelay = Boolean(noDelay);
                if (this._socketId !== null) {
                    host.netSocketSetNoDelay(this._socketId, this._noDelay);
                }
                return this;
            }

            setKeepAlive(enable = false, initialDelay = 0) {
                this._keepAlive = Boolean(enable);
                this._keepAliveInitialDelay = Number(initialDelay) || 0;
                if (this._socketId !== null) {
                    host.netSocketSetKeepAlive(this._socketId, this._keepAlive, this._keepAliveInitialDelay);
                }
                return this;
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
                if (typeof callback === "function") {
                    this.once("timeout", callback);
                }
                this.timeout = typeof timeout === "number" && timeout > 0 ? timeout : 0;
                this._resetSocketTimeout();
                return this;
            }

            ref() {
                this._unrefed = false;
                if (this._socketId !== null && typeof host.netSocketRef === "function") {
                    host.netSocketRef(this._socketId);
                }
                return this;
            }

            unref() {
                this._unrefed = true;
                if (this._socketId !== null && typeof host.netSocketUnref === "function") {
                    host.netSocketUnref(this._socketId);
                }
                return this;
            }
        }

        function normalizeServerListenArgs(portOrOpts, hostOrCb, backlogOrCb, maybeCb) {
            let port = 0;
            let hostName = undefined;
            let path = undefined;
            let backlog = 511;
            let ipv6Only = false;
            let cb = null;

            if (portOrOpts && typeof portOrOpts === "object") {
                if (ownOpt(portOrOpts, "path") !== undefined) path = String(portOrOpts.path);
                if (ownOpt(portOrOpts, "port") !== undefined) port = Number(portOrOpts.port);
                if (ownOpt(portOrOpts, "host") !== undefined) hostName = String(portOrOpts.host);
                if (ownOpt(portOrOpts, "backlog") !== undefined) backlog = Number(portOrOpts.backlog);
                ipv6Only = Boolean(ownOpt(portOrOpts, "ipv6Only"));
                if (typeof hostOrCb === "function") cb = hostOrCb;
            } else if (typeof portOrOpts === "string" && (portOrOpts.trim() === "" || !numberIsInteger(Number(portOrOpts)))) {
                path = portOrOpts;
                if (typeof hostOrCb === "number") {
                    backlog = hostOrCb;
                    if (typeof backlogOrCb === "function") cb = backlogOrCb;
                } else if (typeof hostOrCb === "function") {
                    cb = hostOrCb;
                }
            } else {
                if (portOrOpts !== undefined) port = Number(portOrOpts);
                if (typeof hostOrCb === "string") {
                    hostName = hostOrCb;
                    if (typeof backlogOrCb === "number") {
                        backlog = backlogOrCb;
                        if (typeof maybeCb === "function") cb = maybeCb;
                    } else if (typeof backlogOrCb === "function") {
                        cb = backlogOrCb;
                    }
                } else if (typeof hostOrCb === "number") {
                    backlog = hostOrCb;
                    if (typeof backlogOrCb === "function") cb = backlogOrCb;
                } else if (typeof hostOrCb === "function") {
                    cb = hostOrCb;
                }
            }

            return { port, host: hostName, path, backlog, ipv6Only, cb };
        }

        class Server extends EventEmitter {
            constructor(options, connectionListener) {
                super();
                let opts = {};
                let listener = connectionListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                if (typeof listener === "function") {
                    // Do not snapshot ALS at createServer time. The accept continuation
                    // carries the store into emit("connection").
                    this.on("connection", listener);
                }
                this._allowHalfOpen = ownOpt(opts, "allowHalfOpen") === true;
                this._pauseOnConnect = Boolean(ownOpt(opts, "pauseOnConnect"));
                this._noDelay = ownOpt(opts, "noDelay");
                this._keepAlive = Boolean(ownOpt(opts, "keepAlive"));
                this._keepAliveInitialDelay = Number(ownOpt(opts, "keepAliveInitialDelay") || 0);
                this._serverId = null;
                this._listening = false;
                this._closing = false;
                this._listenToken = {};
                this._connections = new Set();
                const maxConnections = ownOpt(opts, "maxConnections");
                this.maxConnections = maxConnections === undefined || maxConnections === null
                    ? DEFAULT_MAX_SERVER_CONNECTIONS
                    : Number(maxConnections);
            }

            get listening() {
                return this._listening;
            }

            listen(portOrOpts, hostOrCb, backlogOrCb, maybeCb) {
                if (portOrOpts && typeof portOrOpts === "object") {
                    const maxConnections = ownOpt(portOrOpts, "maxConnections");
                    if (maxConnections !== undefined && maxConnections !== null) {
                        this.maxConnections = Number(maxConnections);
                    }
                }
                const parsed = normalizeServerListenArgs(portOrOpts, hostOrCb, backlogOrCb, maybeCb);
                if (parsed.cb) this.once("listening", parsed.cb);
                this._closing = false;
                const listenToken = this._listenToken = { callback: parsed.cb };

                const onListening = (serverId) => {
                    if (this._listenToken !== listenToken || this._closing) {
                        host.netServerClose(serverId);
                        return;
                    }
                    this._serverId = serverId;
                    if (this._unrefed) host.netServerUnref?.(serverId);
                    this._listening = true;
                    listenToken.callback = null;
                    this.emit("listening");
                    this._acceptLoop(listenToken);
                };

                const onError = (err) => {
                    if (this._listenToken !== listenToken || this._closing) return;
                    this._listening = false;
                    if (listenToken.callback) this.removeListener("listening", listenToken.callback);
                    listenToken.callback = null;
                    this.emit("error", err);
                };

                if (parsed.path !== undefined) {
                    host.netUnixListen(parsed.path, parsed.backlog).then(bindAsyncContinuation(onListening), bindAsyncContinuation(onError));
                } else {
                    const bindHost = parsed.host ?? "0.0.0.0";
                    host.netTcpListen(bindHost, parsed.port, parsed.backlog, { ipv6Only: parsed.ipv6Only })
                        .then(bindAsyncContinuation(onListening), bindAsyncContinuation(onError));
                }
                return this;
            }

            _acceptLoop(listenToken) {
                if (this._listenToken !== listenToken || this._serverId === null || this._closing) return;
                const serverId = this._serverId;
                host.netServerAccept(serverId).then(
                    bindAsyncContinuation((socketId) => {
                        if (socketId === null || this._closing || this._listenToken !== listenToken) {
                            if (socketId !== null) host.netSocketDestroy(socketId);
                            this._maybeEmitClose(listenToken);
                            return;
                        }
                        if (this.maxConnections !== undefined && this.maxConnections !== null
                            && this._connections.size >= this.maxConnections) {
                            host.netSocketDestroy(socketId);
                            this._acceptLoop(listenToken);
                            return;
                        }
                        const sock = new Socket({
                            _socketId: socketId,
                            allowHalfOpen: this._allowHalfOpen,
                            noDelay: this._noDelay,
                            keepAlive: this._keepAlive,
                            keepAliveInitialDelay: this._keepAliveInitialDelay,
                        });
                        if (this._noDelay !== undefined) sock.setNoDelay(Boolean(this._noDelay));
                        if (this._keepAlive) sock.setKeepAlive(true, this._keepAliveInitialDelay);
                        this._connections.add(sock);
                        sock.once("close", () => {
                            this._connections.delete(sock);
                            this._maybeEmitClose();
                        });
                        // Schedule the next accept inside the pre-emit snapshot. An
                        // unwrapped connection listener that calls als.enterWith() must
                        // not stain the promise created for the following connection.
                        const continueAccept = bindAsyncContinuation(() => {
                            this._acceptLoop(listenToken);
                        });
                        continueAccept();
                        this.emit("connection", sock);
                        if (!this._pauseOnConnect) {
                            sock._startReadLoop();
                        }
                    }),
                    bindAsyncContinuation((err) => {
                        if (!this._closing && this._listenToken === listenToken) {
                            if (err && (err.code === "EMFILE" || err.code === "ENFILE" || err.code === "ERR_NET_CAPACITY")) {
                                this._acceptLoop(listenToken);
                                return;
                            }
                            this.emit("error", err);
                        }
                        this._maybeEmitClose(listenToken);
                    }),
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
                if (this._serverId === null || typeof host.netServerAddress !== "function") return null;
                return host.netServerAddress(this._serverId);
            }

            getConnections(cb) {
                if (typeof cb === "function") {
                    scheduleMicrotask(() => cb(null, this._connections.size));
                }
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
                if (typeof cb === "function") {
                    this.once("close", cb);
                }
                if (this._closing) return this;
                this._closing = true;
                this._listening = false;
                if (token.callback) this.removeListener("listening", token.callback);
                token.callback = null;
                const id = this._serverId;
                this._serverId = null;
                if (id !== null) {
                    try {
                        host.netServerClose(id);
                    } catch {
                        // Ignore close errors.
                    }
                }
                this._maybeEmitClose();
                return this;
            }

            closeAllConnections() {
                for (const sock of this._connections) {
                    sock.destroy();
                }
                this._connections.clear();
                this._maybeEmitClose();
            }

            dropConnections() {
                this.closeAllConnections();
            }

            ref() {
                this._unrefed = false;
                if (this._serverId !== null && typeof host.netServerRef === "function") {
                    host.netServerRef(this._serverId);
                }
                return this;
            }

            unref() {
                this._unrefed = true;
                if (this._serverId !== null && typeof host.netServerUnref === "function") {
                    host.netServerUnref(this._serverId);
                }
                return this;
            }
        }

        function createServerFn(options, connectionListener) {
            return new Server(options, connectionListener);
        }

        function connectFn(portOrOpts, hostOrCb, maybeCb) {
            const { options, cb } = normalizeNetConnectArgs(portOrOpts, hostOrCb, maybeCb);
            const sock = new Socket(options);
            return sock.connect(options, cb);
        }

        netMod = Object.freeze({
            BlockList,
            Server,
            Socket,
            SocketAddress,
            connect: connectFn,
            createConnection: connectFn,
            createServer: createServerFn,
            getDefaultAutoSelectFamily: getDefaultAutoSelectFamilyFn,
            getDefaultAutoSelectFamilyAttemptTimeout: getDefaultAutoSelectFamilyAttemptTimeoutFn,
            isIP: isIPFn,
            isIPv4: isIPv4Fn,
            isIPv6: isIPv6Fn,
            setDefaultAutoSelectFamily: setDefaultAutoSelectFamilyFn,
            setDefaultAutoSelectFamilyAttemptTimeout: setDefaultAutoSelectFamilyAttemptTimeoutFn,
        });
    }
