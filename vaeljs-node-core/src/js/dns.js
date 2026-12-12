    // -------------------------------------------------------------------------
    // node:dns & node:dns/promises
    // -------------------------------------------------------------------------
    let dnsMod = null;
    let dnsPromisesMod = null;

    if (typeof host.netTcpConnect === "function" && netMod !== null) {
        const DNS_CONSTANTS = {
            ADDRCONFIG: 32,
            V4MAPPED: 8,
            ALL: 16,
            NODATA: "ENODATA",
            FORMERR: "EFORMERR",
            SERVFAIL: "ESERVFAIL",
            NOTFOUND: "ENOTFOUND",
            NOTIMP: "ENOTIMP",
            REFUSED: "EREFUSED",
            BADQUERY: "EBADQUERY",
            BADNAME: "EBADNAME",
            BADFAMILY: "EBADFAMILY",
            BADRESP: "EBADRESP",
            CONNREFUSED: "ECONNREFUSED",
            TIMEOUT: "ETIMEOUT",
            EOF: "EOF",
            FILE: "EFILE",
            NOMEM: "ENOMEM",
            DESTRUCTION: "EDESTRUCTION",
            BADSTR: "EBADSTR",
            BADFLAGS: "EBADFLAGS",
            NONAME: "ENONAME",
            BADHINTS: "EBADHINTS",
            NOTINITIALIZED: "ENOTINITIALIZED",
            LOADIPHLPAPI: "ELOADIPHLPAPI",
            ADDRGETNETWORKPARAMS: "EADDRGETNETWORKPARAMS",
            CANCELLED: "ECANCELLED",
        };

        let defaultResultOrder = "verbatim";
        let defaultServers = typeof host.dnsGetServers === "function"
            ? host.dnsGetServers().slice()
            : ["127.0.0.53"];

        function getDefaultResultOrderFn() {
            return defaultResultOrder;
        }

        function setDefaultResultOrderFn(order) {
            if (order !== "ipv4first" && order !== "ipv6first" && order !== "verbatim") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "order must be 'ipv4first', 'ipv6first', or 'verbatim'",
                );
            }
            defaultResultOrder = order;
        }

        function validateDnsServers(servers) {
            if (!arrayIsArray(servers)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "servers must be an array");
            }
            const normalized = [];
            for (let i = 0; i < servers.length; i++) {
                const entry = assertString(servers[i], "servers[]");
                if (netMod.isIP(entry) !== 0) {
                    normalized.push(entry);
                } else {
                    const parsed = netMod.SocketAddress.parse(entry);
                    if (!parsed) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid DNS server address: ${entry}`);
                    }
                    normalized.push(entry);
                }
            }
            return normalized;
        }

        function getServersFn() {
            return defaultServers.slice();
        }

        function setServersFn(servers) {
            defaultServers = validateDnsServers(servers);
        }

        function parseLookupOptions(options) {
            if (options === undefined || options === null) {
                return { family: 0, hints: 0, all: false, order: defaultResultOrder };
            }
            if (typeof options === "number") {
                if (options !== 0 && options !== 4 && options !== 6) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "family must be 0, 4, or 6");
                }
                return { family: options, hints: 0, all: false, order: defaultResultOrder };
            }
            if (typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object or integer");
            }
            const family = ownOpt(options, "family") ?? 0;
            if (family !== 0 && family !== 4 && family !== 6 && family !== "IPv4" && family !== "IPv6") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "family must be 0, 4, 6, 'IPv4', or 'IPv6'");
            }
            const famNum = family === "IPv4" ? 4 : family === "IPv6" ? 6 : family;
            const hints = Number(ownOpt(options, "hints") ?? 0);
            const all = Boolean(ownOpt(options, "all"));
            const verbatim = ownOpt(options, "verbatim");
            let order = ownOpt(options, "order");
            if (order === undefined) {
                order = verbatim === true ? "verbatim" : verbatim === false ? "ipv4first" : defaultResultOrder;
            }
            return { family: famNum, hints, all, order };
        }

        function sortLookupEntries(entries, order) {
            if (order === "ipv4first") {
                return entries.slice().sort((a, b) => a.family - b.family);
            }
            if (order === "ipv6first") {
                return entries.slice().sort((a, b) => b.family - a.family);
            }
            return entries;
        }

        async function dnsLookupPromise(hostname, options) {
            const name = assertString(hostname, "hostname");
            const opts = parseLookupOptions(options);
            const ipVer = netMod.isIP(name);
            if (ipVer !== 0) {
                if (opts.family !== 0 && opts.family !== ipVer) {
                    throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "IP address does not match requested family");
                }
                const single = { address: name, family: ipVer };
                return opts.all ? [single] : single;
            }
            const raw = await host.dnsLookup(name, opts);
            const list = arrayIsArray(raw) ? raw : [raw];
            const sorted = sortLookupEntries(list, opts.order);
            if (opts.all) return sorted;
            if (sorted.length === 0) {
                throw makeNodeError(makeError, "ENOTFOUND", `getaddrinfo ENOTFOUND ${name}`);
            }
            return sorted[0];
        }

        async function dnsLookupServicePromise(address, port) {
            const addr = assertString(address, "address");
            if (netMod.isIP(addr) === 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "address must be a valid IP address");
            }
            const portNum = Number(port);
            if (!numberIsInteger(portNum) || portNum < 0 || portNum > 65535) {
                throw makeNodeError(makeRangeError, "ERR_SOCKET_BAD_PORT", "port must be in 0..=65535");
            }
            return host.dnsLookupService(addr, portNum);
        }

        function ipToReversePtrName(ip) {
            const ver = netMod.isIP(ip);
            if (ver === 4) {
                return `${ip.split(".").reverse().join(".")}.in-addr.arpa`;
            }
            if (ver === 6) {
                // Convert trailing dotted IPv4 segment (e.g. ::ffff:1.2.3.4) to two 16-bit hex groups.
                let normalized = ip;
                const lastColon = ip.lastIndexOf(":");
                if (lastColon !== -1 && ip.slice(lastColon + 1).includes(".")) {
                    const octets = ip.slice(lastColon + 1).split(".").map(Number);
                    const hi = ((octets[0] << 8) | octets[1]).toString(16);
                    const lo = ((octets[2] << 8) | octets[3]).toString(16);
                    normalized = `${ip.slice(0, lastColon)}:${hi}:${lo}`;
                }
                // Expand compressed IPv6 to 32 nibbles.
                const parts = normalized.split("::");
                const left = parts[0] ? parts[0].split(":") : [];
                const right = parts.length > 1 && parts[1] ? parts[1].split(":") : [];
                const fill = 8 - (left.length + right.length);
                const groups = [...left, ...new Array(Math.max(0, fill)).fill("0"), ...right];
                const hex = groups.map((g) => g.padStart(4, "0")).join("");
                return `${hex.split("").reverse().join(".")}.ip6.arpa`;
            }
            throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${ip}`);
        }

        class ResolverBase {
            constructor() {
                this._servers = null;
                this._localIpv4 = undefined;
                this._localIpv6 = undefined;
                this._cancelled = false;
            }

            getServers() {
                return (this._servers ?? defaultServers).slice();
            }

            setServers(servers) {
                this._servers = validateDnsServers(servers);
            }

            setLocalAddress(ipv4, ipv6) {
                if (ipv4 !== undefined && ipv4 !== "" && netMod.isIP(ipv4) !== 4) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid IPv4 local address: ${ipv4}`);
                }
                if (ipv6 !== undefined && ipv6 !== "" && netMod.isIP(ipv6) !== 6) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid IPv6 local address: ${ipv6}`);
                }
                this._localIpv4 = ipv4 || undefined;
                this._localIpv6 = ipv6 || undefined;
            }

            cancel() {
                this._cancelled = true;
            }

            async _query(hostname, rrtype) {
                const name = assertString(hostname, "hostname");
                if (this._cancelled) {
                    throw makeNodeError(makeError, "ECANCELLED", "DNS query cancelled");
                }
                const servers = this._servers ?? defaultServers;
                const localAddrs = (this._localIpv4 !== undefined || this._localIpv6 !== undefined)
                    ? { localIpv4: this._localIpv4, localIpv6: this._localIpv6 }
                    : undefined;
                return host.dnsUdpQuery(name, rrtype, servers, localAddrs);
            }

            resolve4(hostname, options) {
                return this._query(hostname, "A").then((records) => {
                    if (options && options.ttl) return records;
                    return records.map((r) => (typeof r === "string" ? r : r.address));
                });
            }

            resolve6(hostname, options) {
                return this._query(hostname, "AAAA").then((records) => {
                    if (options && options.ttl) return records;
                    return records.map((r) => (typeof r === "string" ? r : r.address));
                });
            }

            resolveCname(hostname) { return this._query(hostname, "CNAME"); }
            resolveMx(hostname) { return this._query(hostname, "MX"); }
            resolveNaptr(hostname) { return this._query(hostname, "NAPTR"); }
            resolveNs(hostname) { return this._query(hostname, "NS"); }
            resolvePtr(hostname) { return this._query(hostname, "PTR"); }
            resolveSoa(hostname) {
                return this._query(hostname, "SOA").then((recs) => (arrayIsArray(recs) ? recs[0] : recs));
            }
            resolveSrv(hostname) { return this._query(hostname, "SRV"); }
            resolveTxt(hostname) { return this._query(hostname, "TXT"); }
            resolveAny(hostname) { return this._query(hostname, "ANY"); }
            reverse(ip) { return this.resolvePtr(ipToReversePtrName(ip)); }

            resolve(hostname, rrtype = "A") {
                const t = String(rrtype).toUpperCase();
                switch (t) {
                    case "A": return this.resolve4(hostname);
                    case "AAAA": return this.resolve6(hostname);
                    case "ANY": return this.resolveAny(hostname);
                    case "CNAME": return this.resolveCname(hostname);
                    case "MX": return this.resolveMx(hostname);
                    case "NAPTR": return this.resolveNaptr(hostname);
                    case "NS": return this.resolveNs(hostname);
                    case "PTR": return this.resolvePtr(hostname);
                    case "SOA": return this.resolveSoa(hostname);
                    case "SRV": return this.resolveSrv(hostname);
                    case "TXT": return this.resolveTxt(hostname);
                    default:
                        return bootPromiseReject(
                            makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `Unknown DNS rrtype: ${rrtype}`),
                        );
                }
            }
        }

        const defaultPromisesResolver = new ResolverBase();

        class PromisesResolver extends ResolverBase {}

        dnsPromisesMod = {
            ...DNS_CONSTANTS,
            Resolver: PromisesResolver,
            getDefaultResultOrder: getDefaultResultOrderFn,
            getServers: getServersFn,
            lookup: dnsLookupPromise,
            lookupService: dnsLookupServicePromise,
            resolve: (h, rrtype) => defaultPromisesResolver.resolve(h, rrtype),
            resolve4: (h, opts) => defaultPromisesResolver.resolve4(h, opts),
            resolve6: (h, opts) => defaultPromisesResolver.resolve6(h, opts),
            resolveAny: (h) => defaultPromisesResolver.resolveAny(h),
            resolveCname: (h) => defaultPromisesResolver.resolveCname(h),
            resolveMx: (h) => defaultPromisesResolver.resolveMx(h),
            resolveNaptr: (h) => defaultPromisesResolver.resolveNaptr(h),
            resolveNs: (h) => defaultPromisesResolver.resolveNs(h),
            resolvePtr: (h) => defaultPromisesResolver.resolvePtr(h),
            resolveSoa: (h) => defaultPromisesResolver.resolveSoa(h),
            resolveSrv: (h) => defaultPromisesResolver.resolveSrv(h),
            resolveTxt: (h) => defaultPromisesResolver.resolveTxt(h),
            reverse: (ip) => defaultPromisesResolver.reverse(ip),
            setDefaultResultOrder: setDefaultResultOrderFn,
            setServers: setServersFn,
        };
        dnsPromisesMod.promises = dnsPromisesMod;
        Object.freeze(dnsPromisesMod);

        function wrapDnsCallback(promise, callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            promise.then(
                (res) => callback(null, res),
                (err) => callback(err),
            );
        }

        class CallbackResolver extends ResolverBase {
            resolve(hostname, rrtypeOrCb, maybeCb) {
                let rrtype = "A";
                let cb = maybeCb;
                if (typeof rrtypeOrCb === "function") cb = rrtypeOrCb;
                else if (rrtypeOrCb !== undefined) rrtype = rrtypeOrCb;
                wrapDnsCallback(super.resolve(hostname, rrtype), cb);
            }
            resolve4(hostname, optsOrCb, maybeCb) {
                const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
                const opts = typeof optsOrCb === "function" ? undefined : optsOrCb;
                wrapDnsCallback(super.resolve4(hostname, opts), cb);
            }
            resolve6(hostname, optsOrCb, maybeCb) {
                const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
                const opts = typeof optsOrCb === "function" ? undefined : optsOrCb;
                wrapDnsCallback(super.resolve6(hostname, opts), cb);
            }
            resolveAny(h, cb) { wrapDnsCallback(super.resolveAny(h), cb); }
            resolveCname(h, cb) { wrapDnsCallback(super.resolveCname(h), cb); }
            resolveMx(h, cb) { wrapDnsCallback(super.resolveMx(h), cb); }
            resolveNaptr(h, cb) { wrapDnsCallback(super.resolveNaptr(h), cb); }
            resolveNs(h, cb) { wrapDnsCallback(super.resolveNs(h), cb); }
            resolvePtr(h, cb) { wrapDnsCallback(super.resolvePtr(h), cb); }
            resolveSoa(h, cb) { wrapDnsCallback(super.resolveSoa(h), cb); }
            resolveSrv(h, cb) { wrapDnsCallback(super.resolveSrv(h), cb); }
            resolveTxt(h, cb) { wrapDnsCallback(super.resolveTxt(h), cb); }
            reverse(ip, cb) { wrapDnsCallback(super.reverse(ip), cb); }
        }

        const defaultCbResolver = new CallbackResolver();

        function lookupCb(hostname, optionsOrCb, maybeCb) {
            let options = optionsOrCb;
            let cb = maybeCb;
            if (typeof optionsOrCb === "function") {
                cb = optionsOrCb;
                options = undefined;
            }
            if (typeof cb !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            dnsLookupPromise(hostname, options).then(
                (res) => {
                    if (arrayIsArray(res)) cb(null, res);
                    else cb(null, res.address, res.family);
                },
                (err) => cb(err),
            );
        }

        function lookupServiceCb(address, port, cb) {
            if (typeof cb !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            dnsLookupServicePromise(address, port).then(
                (res) => cb(null, res.hostname, res.service),
                (err) => cb(err),
            );
        }

        dnsMod = Object.freeze({
            ...DNS_CONSTANTS,
            Resolver: CallbackResolver,
            getDefaultResultOrder: getDefaultResultOrderFn,
            getServers: getServersFn,
            lookup: lookupCb,
            lookupService: lookupServiceCb,
            promises: dnsPromisesMod,
            resolve: (h, r, c) => defaultCbResolver.resolve(h, r, c),
            resolve4: (h, o, c) => defaultCbResolver.resolve4(h, o, c),
            resolve6: (h, o, c) => defaultCbResolver.resolve6(h, o, c),
            resolveAny: (h, c) => defaultCbResolver.resolveAny(h, c),
            resolveCname: (h, c) => defaultCbResolver.resolveCname(h, c),
            resolveMx: (h, c) => defaultCbResolver.resolveMx(h, c),
            resolveNaptr: (h, c) => defaultCbResolver.resolveNaptr(h, c),
            resolveNs: (h, c) => defaultCbResolver.resolveNs(h, c),
            resolvePtr: (h, c) => defaultCbResolver.resolvePtr(h, c),
            resolveSoa: (h, c) => defaultCbResolver.resolveSoa(h, c),
            resolveSrv: (h, c) => defaultCbResolver.resolveSrv(h, c),
            resolveTxt: (h, c) => defaultCbResolver.resolveTxt(h, c),
            reverse: (ip, c) => defaultCbResolver.reverse(ip, c),
            setDefaultResultOrder: setDefaultResultOrderFn,
            setServers: setServersFn,
        });
    }
