    // -------------------------------------------------------------------------
    // node:net
    // -------------------------------------------------------------------------
    let netMod = null;

    // Private native-handle storage (NNET-04): socket/server ids and dial
    // tokens live in WeakMaps keyed by the JS object, never as readable or
    // forgeable own properties, and are never read from user options.
    const netSocketStateMap = new makeWeakMap();
    function netSocketStateOf(obj) {
        let state = weakMapGet(netSocketStateMap, obj);
        if (state === undefined) {
            state = { id: null, token: null };
            weakMapSet(netSocketStateMap, obj, state);
        }
        return state;
    }
    function getNetSocketId(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        const state = weakMapGet(netSocketStateMap, obj);
        return state ? state.id : null;
    }
    function setNetSocketId(obj, id) {
        netSocketStateOf(obj).id = id;
    }
    function getNetSocketToken(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        const state = weakMapGet(netSocketStateMap, obj);
        return state ? state.token : null;
    }
    function setNetSocketToken(obj, token) {
        netSocketStateOf(obj).token = token;
    }
    const netServerStateMap = new makeWeakMap();
    function getNetServerId(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        return weakMapGet(netServerStateMap, obj) ?? null;
    }
    function setNetServerId(obj, id) {
        weakMapSet(netServerStateMap, obj, id);
    }
    // Shared pending-dial cancel-token allocator (H2): the net and tls
    // facades draw from the same high-bit namespace so a dial token can
    // never collide (or cross-cancel) between the two modules. Defined at
    // factory top level so the eager factory (single scope) and the lazy
    // groups (via the net group's internal export) share one counter.
    const CONNECT_TOKEN_MIN = 0x80000000;
    const CONNECT_TOKEN_MAX = 0xffffffff;
    let nextConnectTokenValue = CONNECT_TOKEN_MIN;
    function allocNetConnectToken() {
        const token = nextConnectTokenValue;
        nextConnectTokenValue = token >= CONNECT_TOKEN_MAX ? CONNECT_TOKEN_MIN : token + 1;
        return token;
    }
    // R5-M3: species-free fire-and-forget promise reactions for host
    // promises (mirrors `tlsAttachPromise` in tls.js). `bootPromiseThen`
    // goes through `Promise.prototype.then`, which consults
    // `promise.constructor[Symbol.species]`; the native attach op
    // creates a base-%Promise% derived promise without reading species.
    function netAttachPromise(promise, onFulfilled, onRejected) {
        if (typeof host.utilAttachPromiseReaction === "function") {
            try {
                if (host.utilAttachPromiseReaction(promise, onFulfilled, onRejected)) return;
            } catch { /* fall through to the intrinsic below */ }
        }
        bootPromiseThen(promise, onFulfilled, onRejected);
    }
    // R5-M3: array appends via `defineDataProp` only — a live `.push`
    // (even boot-captured) performs `[[Set]]` on the target index, so an
    // `Array.prototype[i]` accessor could intercept the write.
    function netPush(arr, value) {
        defineDataProp(arr, arr.length, value);
    }
    const netBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
    const netSetAdd = netBootProtos && typeof netBootProtos.setAddIntrinsic === "function"
        ? netBootProtos.setAddIntrinsic
        : fnCallBind(Set.prototype.add);
    const netSetDelete = netBootProtos && typeof netBootProtos.setDeleteIntrinsic === "function"
        ? netBootProtos.setDeleteIntrinsic
        : fnCallBind(Set.prototype.delete);
    const netSetSizeGet = netBootProtos && typeof netBootProtos.setSizeGet === "function"
        ? netBootProtos.setSizeGet
        : null;
    function netSetSize(set) {
        if (netSetSizeGet) {
            try { return netSetSizeGet(set); } catch { /* fall through */ }
        }
        return set.size;
    }
    function netSetSnapshot(set) {
        const out = [];
        if (netBootProtos && typeof netBootProtos.setValuesIntrinsic === "function"
            && typeof netBootProtos.setIterProtoNext === "function") {
            const iter = netBootProtos.setValuesIntrinsic(set);
            for (;;) {
                const step = netBootProtos.setIterProtoNext(iter);
                if (step.done) break;
                netPush(out, step.value);
            }
            return out;
        }
        for (const value of set) netPush(out, value);
        return out;
    }
    // R5-M1: null-prototype options bag copy (own keys via defineDataProp).
    function netCopyOwnIntoNull(target, source) {
        if (!source || typeof source !== "object") return target;
        const keys = typeof objectKeys === "function" ? objectKeys(source) : Object.keys(source);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            defineDataProp(target, key, source[key]);
        }
        return target;
    }

    if (typeof host.netTcpConnect === "function") {
        let defaultAutoSelectFamily = true;
        let defaultAutoSelectFamilyAttemptTimeout = 250;
        // Socket IDs stay below 0x80000000; pending-dial cancel tokens use
        // the disjoint high-bit namespace (see allocNetConnectToken above)
        // so the two can never collide.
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
                const familyOpt = ownOpt(opts, "family");
                const family = familyOpt !== undefined ? stringToLowerCase(String(familyOpt)) : "ipv4";
                if (family !== "ipv4" && family !== "ipv6") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "family must be 'ipv4' or 'ipv6'");
                }
                const addressOpt = ownOpt(opts, "address");
                const address = addressOpt !== undefined
                    ? String(addressOpt)
                    : (family === "ipv4" ? "127.0.0.1" : "::");
                const expectedVer = family === "ipv4" ? 4 : 6;
                if (isIPFn(address) !== expectedVer) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ADDRESS", `Invalid ${family} address`);
                }
                const portOpt = ownOpt(opts, "port");
                const port = portOpt !== undefined ? Number(portOpt) : 0;
                if (!numberIsInteger(port) || port < 0 || port > 65535) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "port must be in 0..=65535");
                }
                const flowlabelOpt = ownOpt(opts, "flowlabel");
                const flowlabel = flowlabelOpt !== undefined ? Number(flowlabelOpt) : 0;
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
                netPush(this._rules, {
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
                netPush(this._rules, {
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
                netPush(this._rules, {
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
                const out = [];
                for (let i = 0; i < this._rules.length; i++) netPush(out, this._rules[i].label);
                return out;
            }
        }

        function normalizeNetConnectArgs(portOrOpts, hostOrCb, maybeCb) {
            // R5-M1: `options` is a null-prototype bag and EVERY field is
            // installed with `defineDataProp`, so polluted
            // `Object.prototype` data/accessor properties (`host`, `port`,
            // `path`, …) can never bleed into or intercept the bag that
            // `Socket.connect` later reads once via `ownOpt`.
            let options = objectCreate(null);
            let cb = null;
            if (portOrOpts && typeof portOrOpts === "object") {
                netCopyOwnIntoNull(options, portOrOpts);
                if (typeof hostOrCb === "function") cb = hostOrCb;
                else if (typeof maybeCb === "function") cb = maybeCb;
            } else if (typeof portOrOpts === "string") {
                const asNum = Number(portOrOpts);
                if (portOrOpts.trim() !== "" && numberIsInteger(asNum) && asNum >= 0 && asNum <= 65535) {
                    defineDataProp(options, "port", asNum);
                    if (typeof hostOrCb === "string") {
                        defineDataProp(options, "host", hostOrCb);
                        if (typeof maybeCb === "function") cb = maybeCb;
                    } else if (typeof hostOrCb === "function") {
                        cb = hostOrCb;
                    }
                } else {
                    defineDataProp(options, "path", portOrOpts);
                    if (typeof hostOrCb === "function") cb = hostOrCb;
                    else if (typeof maybeCb === "function") cb = maybeCb;
                }
            } else {
                defineDataProp(options, "port", portOrOpts);
                if (typeof hostOrCb === "string") {
                    defineDataProp(options, "host", hostOrCb);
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
                if (ownOpt(opts, "fd") !== undefined) {
                    throw makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "Socket fd option is not supported by this engine",
                    );
                }
                super({ allowHalfOpen: false, ...opts });
                setNetSocketId(this, null);
                this.connecting = false;
                this.pending = true;
                this.autoSelectFamilyAttemptedAddresses = undefined;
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
                this._noDelay = ownOpt(opts, "noDelay");
                this._keepAlive = Boolean(ownOpt(opts, "keepAlive"));
                this._keepAliveInitialDelay = Number(ownOpt(opts, "keepAliveInitialDelay") || 0);

            }

            get bufferSize() {
                return this.writableLength ?? 0;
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
                const socketId = getNetSocketId(this);
                if (socketId === null || typeof host.netSocketAddress !== "function") return;
                const info = host.netSocketAddress(socketId);
                if (info && typeof info === "object") {
                    this.localAddress = info.localAddress;
                    this.localPort = info.localPort;
                    this.localFamily = info.localFamily;
                    this.remoteAddress = info.remoteAddress;
                    this.remotePort = info.remotePort;
                    this.remoteFamily = info.remoteFamily;
                    if (info.autoSelectFamilyAttemptedAddresses !== undefined) {
                        this.autoSelectFamilyAttemptedAddresses =
                            info.autoSelectFamilyAttemptedAddresses;
                    }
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
                if (this.destroyed) {
                    throw makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot call connect after a stream was destroyed");
                }
                if (this.connecting) {
                    throw makeNodeError(makeError, "ERR_SOCKET_ALREADY_CONNECTED", "Socket is already connecting");
                }
                if (getNetSocketId(this) !== null) {
                    // Already connected: Node re-fires the connect callback
                    // asynchronously without a second dial (NNET-06 guard
                    // applies to the in-flight case above, which would leak).
                    if (cb) scheduleMicrotask(bindAsyncContinuation(cb));
                    return this;
                }
                const requestedNoDelay = ownOpt(options, "noDelay");
                if (requestedNoDelay !== undefined) this._noDelay = requestedNoDelay;
                const requestedKeepAlive = ownOpt(options, "keepAlive");
                if (requestedKeepAlive !== undefined) this._keepAlive = Boolean(requestedKeepAlive);
                const requestedKeepAliveDelay = ownOpt(options, "keepAliveInitialDelay");
                if (requestedKeepAliveDelay !== undefined) {
                    this._keepAliveInitialDelay = Number(requestedKeepAliveDelay) || 0;
                }
                if (cb) this.once("connect", bindAsyncContinuation(cb));
                this.connecting = true;
                this.pending = false;
                const timeoutOpt = ownOpt(options, "timeout");
                if (typeof timeoutOpt === "number" && timeoutOpt > 0) {
                    this.timeout = timeoutOpt;
                }
                this._resetSocketTimeout();
                const signalOpt = ownOpt(options, "signal");
                if (signalOpt && typeof signalOpt.addEventListener === "function") {
                    if (signalOpt.aborted) {
                        scheduleMicrotask(() => this.destroy(
                            makeNodeError(makeError, "ERR_ABORTED", "The operation was aborted"),
                        ));
                    } else {
                        signalOpt.addEventListener("abort", () => {
                            this.destroy(makeNodeError(makeError, "ERR_ABORTED", "The operation was aborted"));
                        }, { once: true });
                    }
                }
                const token = allocNetConnectToken();
                setNetSocketToken(this, token);

                const onConnected = (socketId) => {
                    setNetSocketToken(this, null);
                    if (this.destroyed) {
                        try {
                            host.netSocketDestroy(socketId);
                        } catch {
                            // Socket may already be closed host-side.
                        }
                        return;
                    }
                    setNetSocketId(this, socketId);
                    if (this._unrefed) host.netSocketUnref?.(socketId);
                    this.connecting = false;
                    try {
                        this._refreshAddresses();
                        if (this._noDelay !== undefined) {
                            host.netSocketSetNoDelay(socketId, Boolean(this._noDelay));
                        }
                        if (this._keepAlive) {
                            host.netSocketSetKeepAlive(socketId, true, this._keepAliveInitialDelay);
                        }
                    } catch (setupErr) {
                        if (setupErr && setupErr.code === "ERR_STREAM_DESTROYED") {
                            this.destroy();
                        } else {
                            onFailed(setupErr);
                        }
                        return;
                    }
                    const waiters = this._connectWaiters;
                    this._connectWaiters = [];
                    for (let i = 0; i < waiters.length; i++) {
                        waiters[i](null);
                    }
                    this.emit("connect");
                    this.emit("ready");
                    this._startReadLoop();
                };

                const onFailed = (err) => {
                    setNetSocketToken(this, null);
                    this.connecting = false;
                    if (this.destroyed) return;
                    const waiters = this._connectWaiters;
                    this._connectWaiters = [];
                    for (let i = 0; i < waiters.length; i++) {
                        waiters[i](err);
                    }
                    this.destroy(err);
                };

                // M2: every connect option is read ONCE via ownOpt into a
                // local; nothing below re-reads `options.*` (prototype
                // pollution and getter TOCTOU cannot inject values).
                const optPath = ownOpt(options, "path");
                const optPort = ownOpt(options, "port");
                const optHost = ownOpt(options, "host");
                const optLocalAddress = ownOpt(options, "localAddress");
                const optLocalPort = ownOpt(options, "localPort");
                const optFamily = ownOpt(options, "family");
                const optHints = ownOpt(options, "hints");
                const optAutoSelect = ownOpt(options, "autoSelectFamily") ?? defaultAutoSelectFamily;
                const optAttemptTimeout =
                    ownOpt(options, "autoSelectFamilyAttemptTimeout") ?? defaultAutoSelectFamilyAttemptTimeout;

                const dialResolved = (hostName) => {
                    dialList([hostName]);
                };

                const dialList = (hosts) => {
                    // REV-1: a destroyed/cancelled socket must never start
                    // a late native dial (delayed lookup callback).
                    if (this.destroyed || getNetSocketToken(this) === null) return;
                    if (typeof optPath === "string" && optPath.length > 0) {
                        netAttachPromise(
                            host.netUnixConnect(optPath, token),
                            bindAsyncContinuation(onConnected),
                            bindAsyncContinuation(onFailed),
                        );
                        return;
                    }
                    const port = Number(optPort);
                    if (!numberIsInteger(port) || port < 1 || port > 65535) {
                        setNetSocketToken(this, null);
                        this.connecting = false;
                        throw makeNodeError(makeRangeError, "ERR_SOCKET_BAD_PORT", "Port should be > 0 and < 65536");
                    }
                    const connectOpts = objectCreate(null);
                    defineDataProp(connectOpts, "localAddress", optLocalAddress);
                    defineDataProp(connectOpts, "localPort", optLocalPort);
                    defineDataProp(connectOpts, "family", optFamily);
                    defineDataProp(connectOpts, "autoSelectFamily", optAutoSelect);
                    defineDataProp(connectOpts, "autoSelectFamilyAttemptTimeout", optAttemptTimeout);
                    defineDataProp(connectOpts, "cancelToken", token);
                    const tryDial = (index) => {
                        if (this.destroyed || getNetSocketToken(this) === null) return;
                        netAttachPromise(
                            host.netTcpConnect(hosts[index], port, connectOpts),
                            bindAsyncContinuation(onConnected),
                            bindAsyncContinuation((err) => {
                                // REV-1: fall back to the next looked-up
                                // address instead of failing the connect.
                                if (index + 1 < hosts.length
                                    && !this.destroyed
                                    && getNetSocketToken(this) !== null
                                    && !(err && err.code === "ECONNABORTED")) {
                                    tryDial(index + 1);
                                } else {
                                    onFailed(err);
                                }
                            }),
                        );
                    };
                    tryDial(0);
                };

                if (typeof optPath === "string" && optPath.length > 0) {
                    dialResolved("localhost");
                } else {
                    const hostName = optHost !== undefined ? String(optHost) : "localhost";
                    const lookupFn = ownOpt(options, "lookup");
                    if (typeof lookupFn === "function") {
                        const autoSelect = optAutoSelect;
                        let settled = false;
                        const done = (err, address) => {
                            if (settled) return;
                            settled = true;
                            // REV-1: lookup resolved after destroy() — do
                            // not start a dial for a dead socket.
                            if (this.destroyed || getNetSocketToken(this) === null) return;
                            if (err) {
                                onFailed(err);
                                return;
                            }
                            // REV-1: `all: true` lookups hand back every
                            // address; dial them in order with fallback.
                            const hosts = [];
                            if (arrayIsArray(address)) {
                                for (let i = 0; i < address.length; i++) {
                                    const entry = address[i];
                                    const addr = entry && typeof entry === "object"
                                        ? ownOpt(entry, "address")
                                        : entry;
                                    if (typeof addr === "string" && addr.length > 0) {
                                        netPush(hosts, addr);
                                    }
                                }
                            } else if (typeof address === "string" && address.length > 0) {
                                netPush(hosts, address);
                            }
                            if (hosts.length === 0) {
                                onFailed(makeNodeError(makeError, "ERR_INVALID_IP_ADDRESS", "lookup returned an invalid address"));
                                return;
                            }
                            try {
                                dialList(hosts);
                            } catch (dialErr) {
                                onFailed(dialErr);
                            }
                        };
                        try {
                            lookupFn(
                                hostName,
                                { family: optFamily, hints: optHints, all: Boolean(autoSelect) },
                                done,
                            );
                        } catch (lookupErr) {
                            settled = true;
                            onFailed(lookupErr);
                        }
                    } else {
                        dialResolved(hostName);
                    }
                }
                return this;
            }

            _startReadLoop() {
                if (this._tlsTransferring || this._readingLoopActive || getNetSocketId(this) === null || this.destroyed) return;
                this._readingLoopActive = true;
                this._readingPaused = false;
                const pump = () => {
                    if (this.destroyed || this._tlsTransferring || getNetSocketId(this) === null || this._readingPaused) {
                        this._readingLoopActive = false;
                        return;
                    }
                    netAttachPromise(host.netSocketRead(getNetSocketId(this)),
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
                            if (err && err.code === "ERR_TLS_TRANSFERRED") return;
                            if (!this.destroyed) {
                                this.destroy(err);
                            }
                        },
                    );
                };
                pump();
            }

            _read() {
                if (getNetSocketId(this) !== null && !this._readingLoopActive && !this.destroyed) {
                    this._startReadLoop();
                }
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                const doWrite = () => {
                    const socketId = getNetSocketId(this);
                    if (this.destroyed || socketId === null) {
                        callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed"));
                        return;
                    }
                    if (bytes.length === 0) {
                        callback();
                        return;
                    }
                    // Split into <=8 MiB host writes so a single write() larger
                    // than the 16 MiB host cap still succeeds (NNET-19).
                    const LIMIT = 8 * 1024 * 1024;
                    let offset = 0;
                    const step = () => {
                        if (this.destroyed || getNetSocketId(this) !== socketId) {
                            callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket was destroyed during write"));
                            return;
                        }
                        const part = uint8ViewSlice(bytes, offset, Math.min(offset + LIMIT, bytes.length));
                        netAttachPromise(host.netSocketWrite(socketId, part),
                            () => {
                                this.bytesWritten += part.length;
                                this._resetSocketTimeout();
                                offset += part.length;
                                if (offset >= bytes.length) callback();
                                else step();
                            },
                            (err) => callback(err),
                        );
                    };
                    step();
                };
                if (getNetSocketId(this) === null && this.connecting) {
                    netPush(this._connectWaiters, (err) => {
                        if (err) callback(err);
                        else doWrite();
                    });
                } else {
                    doWrite();
                }
            }

            _final(callback) {
                const doEnd = () => {
                    const socketId = getNetSocketId(this);
                    if (socketId === null || this.destroyed) {
                        callback();
                        return;
                    }
                    netAttachPromise(host.netSocketEnd(socketId),
                        () => callback(),
                        (err) => callback(err),
                    );
                };
                if (getNetSocketId(this) === null && this.connecting) {
                    netPush(this._connectWaiters, (err) => {
                        if (err) callback(err);
                        else doEnd();
                    });
                } else {
                    doEnd();
                }
            }

            _destroy(err, callback) {
                this._clearSocketTimeout();
                const id = getNetSocketId(this);
                const token = getNetSocketToken(this);
                setNetSocketId(this, null);
                setNetSocketToken(this, null);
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
                const waiters = this._connectWaiters;
                this._connectWaiters = [];
                const destroyErr = err ?? makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket was destroyed");
                for (let i = 0; i < waiters.length; i++) {
                    waiters[i](destroyErr);
                }
                callback(err);
            }

            setNoDelay(noDelay = true) {
                this._noDelay = Boolean(noDelay);
                const socketId = getNetSocketId(this);
                if (socketId !== null) {
                    host.netSocketSetNoDelay(socketId, this._noDelay);
                }
                return this;
            }

            setKeepAlive(enable = false, initialDelay = 0) {
                this._keepAlive = Boolean(enable);
                this._keepAliveInitialDelay = Number(initialDelay) || 0;
                const socketId = getNetSocketId(this);
                if (socketId !== null) {
                    host.netSocketSetKeepAlive(socketId, this._keepAlive, this._keepAliveInitialDelay);
                }
                return this;
            }

            resetAndDestroy() {
                const socketId = getNetSocketId(this);
                const token = getNetSocketToken(this);
                try {
                    if (socketId !== null && typeof host.netSocketReset === "function") {
                        host.netSocketReset(socketId);
                    } else if (socketId !== null) {
                        host.netSocketDestroy(socketId);
                    } else if (token !== null) {
                        host.netSocketDestroy(token);
                    }
                } catch {
                    // Ignore reset errors; destroy() below still closes.
                }
                return this.destroy();
            }

            destroySoon() {
                if (!this.destroyed) this.end();
            }

            async [Symbol.asyncDispose]() {
                this.destroy();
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
                const refId = getNetSocketId(this);
                if (refId !== null && typeof host.netSocketRef === "function") {
                    host.netSocketRef(refId);
                }
                return this;
            }

            unref() {
                this._unrefed = true;
                const unrefId = getNetSocketId(this);
                if (unrefId !== null && typeof host.netSocketUnref === "function") {
                    host.netSocketUnref(unrefId);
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
            let exclusive;
            let readableAll;
            let writableAll;
            let signal;
            let cb = null;

            if (portOrOpts && typeof portOrOpts === "object") {
                // M2: read each option exactly once into a local.
                const pathOpt = ownOpt(portOrOpts, "path");
                if (pathOpt !== undefined) path = String(pathOpt);
                const portOpt = ownOpt(portOrOpts, "port");
                if (portOpt !== undefined) port = Number(portOpt);
                const hostOpt = ownOpt(portOrOpts, "host");
                if (hostOpt !== undefined) hostName = String(hostOpt);
                const backlogOpt = ownOpt(portOrOpts, "backlog");
                if (backlogOpt !== undefined) backlog = Number(backlogOpt);
                ipv6Only = Boolean(ownOpt(portOrOpts, "ipv6Only"));
                exclusive = ownOpt(portOrOpts, "exclusive");
                readableAll = ownOpt(portOrOpts, "readableAll");
                writableAll = ownOpt(portOrOpts, "writableAll");
                signal = ownOpt(portOrOpts, "signal");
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

            return { port, host: hostName, path, backlog, ipv6Only, exclusive, readableAll, writableAll, signal, cb };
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
                this._highWaterMark = ownOpt(opts, "highWaterMark");
                setNetServerId(this, null);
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
                if (this._listening || getNetServerId(this) !== null
                    || (this._listenToken && this._listenToken.pending && !this._listenToken.closed)
                    || (this._closing && this._listenToken && !this._listenToken.closed)) {
                    throw makeNodeError(makeError, "ERR_SERVER_ALREADY_LISTEN", "Server is already listening");
                }
                if (portOrOpts && typeof portOrOpts === "object") {
                    const maxConnections = ownOpt(portOrOpts, "maxConnections");
                    if (maxConnections !== undefined && maxConnections !== null) {
                        this.maxConnections = Number(maxConnections);
                    }
                }
                const parsed = normalizeServerListenArgs(portOrOpts, hostOrCb, backlogOrCb, maybeCb);
                if (parsed.exclusive === false) {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "exclusive: false (cluster sharing) is not supported");
                }
                if (parsed.cb) this.once("listening", parsed.cb);
                this._closing = false;
                const listenToken = this._listenToken = { callback: parsed.cb, pending: true, everListened: false };
                if (parsed.signal && typeof parsed.signal.addEventListener === "function") {
                    const onAbort = () => this.close();
                    listenToken.abortListener = onAbort;
                    listenToken.signal = parsed.signal;
                    if (parsed.signal.aborted) {
                        scheduleMicrotask(onAbort);
                    } else {
                        parsed.signal.addEventListener("abort", onAbort, { once: true });
                    }
                }

                const onListening = (serverId) => {
                    listenToken.pending = false;
                    listenToken.everListened = true;
                    if (this._listenToken !== listenToken || this._closing) {
                        host.netServerClose(serverId);
                        return;
                    }
                    setNetServerId(this, serverId);
                    if (this._unrefed) host.netServerUnref?.(serverId);
                    this._listening = true;
                    listenToken.callback = null;
                    this.emit("listening");
                    this._acceptLoop(listenToken);
                };

                const onError = (err) => {
                    listenToken.pending = false;
                    if (this._listenToken !== listenToken || this._closing) return;
                    this._listening = false;
                    if (listenToken.callback) this.removeListener("listening", listenToken.callback);
                    listenToken.callback = null;
                    this.emit("error", err);
                };

                if (parsed.path !== undefined) {
                    netAttachPromise(host.netUnixListen(parsed.path, parsed.backlog, {
                        readableAll: Boolean(parsed.readableAll),
                        writableAll: Boolean(parsed.writableAll),
                    }), bindAsyncContinuation(onListening), bindAsyncContinuation(onError));
                } else {
                    const bindHost = parsed.host ?? "::";
                    netAttachPromise(host.netTcpListen(bindHost, parsed.port, parsed.backlog, { ipv6Only: parsed.ipv6Only }), bindAsyncContinuation(onListening), bindAsyncContinuation(onError));
                }
                return this;
            }

            _acceptLoop(listenToken) {
                if (this._listenToken !== listenToken || getNetServerId(this) === null || this._closing) return;
                const serverId = getNetServerId(this);
                netAttachPromise(host.netServerAccept(serverId),
                    bindAsyncContinuation((socketId) => {
                        if (socketId === null || this._closing || this._listenToken !== listenToken) {
                            if (socketId !== null) {
                                try {
                                    host.netSocketDestroy(socketId);
                                } catch {
                                    // Socket may already be closed host-side.
                                }
                            }
                            this._maybeEmitClose(listenToken);
                            return;
                        }
                        if (this.maxConnections !== undefined && this.maxConnections !== null
                            && netSetSize(this._connections) >= this.maxConnections) {
                            try {
                                host.netSocketDestroy(socketId);
                            } catch {
                                // Socket may already be closed host-side.
                            }
                            this._acceptLoop(listenToken);
                            return;
                        }
                        const sock = new Socket({
                            allowHalfOpen: this._allowHalfOpen,
                            noDelay: this._noDelay,
                            keepAlive: this._keepAlive,
                            keepAliveInitialDelay: this._keepAliveInitialDelay,
                            highWaterMark: this._highWaterMark,
                        });
                        setNetSocketId(sock, socketId);
                        sock.pending = false;
                        try {
                            sock._refreshAddresses();
                            if (this._noDelay !== undefined) {
                                sock.setNoDelay(Boolean(this._noDelay));
                            }
                            if (this._keepAlive) {
                                sock.setKeepAlive(true, this._keepAliveInitialDelay);
                            }
                        } catch (setupErr) {
                            sock.destroy();
                            this._acceptLoop(listenToken);
                            if (!(setupErr && setupErr.code === "ERR_STREAM_DESTROYED")) {
                                this.emit("error", setupErr);
                            }
                            return;
                        }
                        netSetAdd(this._connections, sock);
                        sock.once("close", () => {
                            netSetDelete(this._connections, sock);
                            this._maybeEmitClose();
                        });
                        // Schedule the next accept inside the pre-emit snapshot. An
                        // unwrapped connection listener that calls als.enterWith() must
                        // not stain the promise created for the following connection.
                        const continueAccept = bindAsyncContinuation(() => {
                            this._acceptLoop(listenToken);
                        });
                        continueAccept();
                        try {
                            this.emit("connection", sock);
                        } catch (listenerErr) {
                            try {
                                this.emit("error", listenerErr);
                            } catch {
                                // No "error" listener: keep the pump alive.
                            }
                        }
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
                    && netSetSize(this._connections) === 0 && getNetServerId(this) === null) {
                    token.closed = true;
                    this.emit("close");
                }
            }

            address() {
                const serverId = getNetServerId(this);
                if (serverId === null || typeof host.netServerAddress !== "function") return null;
                return host.netServerAddress(serverId);
            }

            getConnections(cb) {
                if (typeof cb === "function") {
                    scheduleMicrotask(() => cb(null, netSetSize(this._connections)));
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
                const notRunning = () => makeNodeError(makeError, "ERR_SERVER_NOT_RUNNING", "Server is not running");
                if (!token.pending && !token.everListened && !this._listening
                    && getNetServerId(this) === null) {
                    // Never listened: Node still emits "close" and reports
                    // ERR_SERVER_NOT_RUNNING to the callback (NNET-21).
                    token.closed = true;
                    this._closing = true;
                    const err = notRunning();
                    scheduleMicrotask(() => {
                        this.emit("close");
                        if (typeof cb === "function") cb(err);
                    });
                    return this;
                }
                if (token.pending) {
                    // Close requested while listen() is in flight: the
                    // listening callback never fires; close reports
                    // ERR_SERVER_NOT_RUNNING after the "close" event.
                    token.closed = true;
                    this._closing = true;
                    this._listening = false;
                    if (token.callback) this.removeListener("listening", token.callback);
                    token.callback = null;
                    const err = notRunning();
                    scheduleMicrotask(() => {
                        this.emit("close");
                        if (typeof cb === "function") cb(err);
                    });
                    return this;
                }
                if (typeof cb === "function") {
                    this.once("close", cb);
                }
                if (this._closing) return this;
                this._closing = true;
                this._listening = false;
                if (token.signal && token.abortListener
                    && typeof token.signal.removeEventListener === "function") {
                    token.signal.removeEventListener("abort", token.abortListener);
                }
                if (token.callback) this.removeListener("listening", token.callback);
                token.callback = null;
                const id = getNetServerId(this);
                setNetServerId(this, null);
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

            async [Symbol.asyncDispose]() {
                await new Promise((resolve) => {
                    this.close(() => resolve());
                });
            }

            closeAllConnections() {
                const conns = netSetSnapshot(this._connections);
                for (let i = 0; i < conns.length; i++) {
                    netSetDelete(this._connections, conns[i]);
                    conns[i].destroy();
                }
                this._maybeEmitClose();
            }

            dropConnections() {
                this.closeAllConnections();
            }

            ref() {
                this._unrefed = false;
                const serverId = getNetServerId(this);
                if (serverId !== null && typeof host.netServerRef === "function") {
                    host.netServerRef(serverId);
                }
                return this;
            }

            unref() {
                this._unrefed = true;
                const serverId = getNetServerId(this);
                if (serverId !== null && typeof host.netServerUnref === "function") {
                    host.netServerUnref(serverId);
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

        netMod = objectFreeze({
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
