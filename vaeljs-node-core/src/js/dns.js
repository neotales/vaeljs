    // -------------------------------------------------------------------------
    // node:dns & node:dns/promises
    // -------------------------------------------------------------------------
    let dnsMod = null;
    let dnsPromisesMod = null;

    // `netMod` is `undefined` (not `null`) when the lazy factory's
    // `_getBuiltin("node:net")` finds `node:net` blocked, so the loose
    // null check is required (NDNS-19).
    if (typeof host.netTcpConnect === "function" && netMod != null && typeof netMod.isIP === "function") {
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
        // NDNS-04: monotonically increasing native cancel tokens.
        let nextDnsQueryToken = 0;
        let defaultServers = typeof host.dnsGetServers === "function"
            ? copyDnsArray(host.dnsGetServers())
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

        // One cap in both engines (NDNS-09/NDNS-14): at most 16 servers
        // per resolver, so a query's overall deadline is never spread
        // over an arbitrary user-supplied list.
        const MAX_DNS_SERVERS_PER_RESOLVER = 16;

        // Shield internal promises so a tampered Promise[Symbol.species]
        // cannot hijack settlement or leak pending query state
        // (mirrors fs.js shieldFsPromise).
        function shieldDnsPromise(promise) {
            try {
                objectDefineProperty(promise, "constructor", { __proto__: null, value: undefined });
            } catch { /* already shielded */ }
            return promise;
        }
        function thenDns(promise, onFulfilled, onRejected) {
            return shieldDnsPromise(bootPromiseThen(shieldDnsPromise(promise), onFulfilled, onRejected));
        }
        // Own non-enumerable `then: undefined` on plain data results so
        // resolving a promise with them never consults a polluted
        // Object.prototype.then (mirrors the host AsyncFsResult shield).
        function shieldDnsValue(value) {
            if (value !== null && (typeof value === "object" || typeof value === "function")) {
                try {
                    objectDefineProperty(value, "then", { __proto__: null, value: undefined, writable: true, enumerable: false, configurable: true });
                } catch { /* frozen or non-configurable result */ }
            }
            return value;
        }
        // Indexed copy via boot-captured defineDataProp (never mutable
        // Array.prototype.push/slice on guest-visible arrays).
        function copyDnsArray(source) {
            const len = source === null || source === undefined ? 0 : source.length;
            const out = [];
            for (let i = 0; i < len; i++) {
                defineDataProp(out, i, ownOpt(source, i));
            }
            return out;
        }
        function nullProtoBag() {
            return objectCreate(null);
        }
        function bagSet(bag, key, value) {
            defineDataProp(bag, key, value);
        }

        function validateDnsServers(servers) {
            if (!arrayIsArray(servers)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "servers must be an array");
            }
            // Snapshot the length once: a getter must not grow the list
            // past the cap between the check and the reads below.
            const len = servers.length;
            if (len > MAX_DNS_SERVERS_PER_RESOLVER) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    `servers must contain at most ${MAX_DNS_SERVERS_PER_RESOLVER} entries`,
                );
            }
            const normalized = [];
            for (let i = 0; i < len; i++) {
                const entry = assertString(ownOpt(servers, i), "servers[]");
                if (netMod.isIP(entry) !== 0) {
                    defineDataProp(normalized, i, entry);
                } else {
                    const parsed = netMod.SocketAddress.parse(entry);
                    if (!parsed) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid DNS server address: ${entry}`);
                    }
                    defineDataProp(normalized, i, entry);
                }
            }
            return normalized;
        }

        function getServersFn() {
            return copyDnsArray(defaultServers);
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
            // NDNS-12/NDNS-16: validate `hints` (only ADDRCONFIG|V4MAPPED|ALL
            // bits are defined) instead of silently dropping unknown bits.
            const hintsRaw = ownOpt(options, "hints") ?? 0;
            if (typeof hintsRaw !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "hints must be a number");
            }
            if (!numberIsInteger(hintsRaw) || hintsRaw < 0 || (hintsRaw & ~(32 | 8 | 16)) !== 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Invalid hints value");
            }
            const hints = hintsRaw;
            const all = Boolean(ownOpt(options, "all"));
            const verbatim = ownOpt(options, "verbatim");
            let order = ownOpt(options, "order");
            if (order === undefined) {
                order = verbatim === true ? "verbatim" : verbatim === false ? "ipv4first" : defaultResultOrder;
            }
            // NDNS-13: unknown `order` values throw synchronously (this
            // runs before any promise is created by the callers below).
            if (order !== "ipv4first" && order !== "ipv6first" && order !== "verbatim") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "order must be 'ipv4first', 'ipv6first', or 'verbatim'",
                );
            }
            return { family: famNum, hints, all, order };
        }

        function sortLookupEntries(entries, order) {
            if (order === "ipv4first") {
                return bootArraySort(copyDnsArray(entries), (a, b) => a.family - b.family);
            }
            if (order === "ipv6first") {
                return bootArraySort(copyDnsArray(entries), (a, b) => b.family - a.family);
            }
            return entries;
        }

        // Not an `async` function: argument validation (family, hints,
        // order) throws synchronously like Node, before any promise is
        // created (NDNS-13/NDNS-16).
        function dnsLookupPromise(hostname, options) {
            const name = assertString(hostname, "hostname");
            const opts = parseLookupOptions(options);
            const ipVer = netMod.isIP(name);
            if (ipVer !== 0) {
                // NDNS-13: the literal wins over a mismatched `family`.
                const single = { address: name, family: ipVer };
                return shieldDnsPromise(bootPromiseResolve(shieldDnsValue(opts.all ? [single] : single)));
            }
            let native;
            try {
                native = host.dnsLookup(name, opts);
            } catch (error) {
                return shieldDnsPromise(bootPromiseReject(error));
            }
            return thenDns(native, (raw) => {
                // Lite host wraps lookup results in a null-proto { rows }
                // envelope; V8 returns the bare array.
                let rawList = raw;
                if (rawList !== null && typeof rawList === "object" && !arrayIsArray(rawList)
                    && hasOwn(rawList, "rows")) {
                    rawList = ownOpt(rawList, "rows");
                }
                const list = arrayIsArray(rawList) ? rawList : [rawList];
                const sorted = sortLookupEntries(list, opts.order);
                if (opts.all) return shieldDnsValue(sorted);
                if (sorted.length === 0) {
                    throw makeNodeError(makeError, "ENOTFOUND", `getaddrinfo ENOTFOUND ${name}`);
                }
                return shieldDnsValue(sorted[0]);
            });
        }

        function dnsLookupServicePromise(address, port) {
            try {
                const addr = assertString(address, "address");
                if (netMod.isIP(addr) === 0) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "address must be a valid IP address");
                }
                const portNum = Number(port);
                if (!numberIsInteger(portNum) || portNum < 0 || portNum > 65535) {
                    throw makeNodeError(makeRangeError, "ERR_SOCKET_BAD_PORT", "port must be in 0..=65535");
                }
                return thenDns(host.dnsLookupService(addr, portNum), (value) => {
                    // Both engines return a null-prototype
                    // { hostname, service } object; copy its own
                    // fields into a shielded plain object for callers.
                    if (value === null || typeof value !== "object") return shieldDnsValue(value);
                    const out = {};
                    defineDataProp(out, "hostname", ownOpt(value, "hostname"));
                    defineDataProp(out, "service", ownOpt(value, "service"));
                    return shieldDnsValue(out);
                }, undefined);
            } catch (error) {
                return shieldDnsPromise(bootPromiseReject(error));
            }
        }

        // Boot-captured string scanning helpers (never mutable
        // String.prototype.split/slice or Array.prototype.reverse/join).
        function splitOnChar(text, ch) {
            const out = [];
            let index = 0;
            for (;;) {
                const at = stringIndexOf(text, ch, index);
                if (at === -1) {
                    defineDataProp(out, out.length, stringSlice(text, index));
                    break;
                }
                defineDataProp(out, out.length, stringSlice(text, index, at));
                index = at + ch.length;
            }
            return out;
        }
        function joinWith(parts, sep) {
            let out = "";
            const len = parts.length;
            for (let i = 0; i < len; i++) {
                if (i > 0) out += sep;
                out += ownOpt(parts, i);
            }
            return out;
        }
        function pad4(text) {
            let out = text;
            while (out.length < 4) out = "0" + out;
            return out;
        }
        function ipToReversePtrName(ip) {
            const ver = netMod.isIP(ip);
            if (ver === 4) {
                const parts = splitOnChar(ip, ".");
                const reversed = [];
                for (let i = parts.length - 1; i >= 0; i--) {
                    defineDataProp(reversed, reversed.length, ownOpt(parts, i));
                }
                return `${joinWith(reversed, ".")}.in-addr.arpa`;
            }
            if (ver === 6) {
                // Convert trailing dotted IPv4 segment (e.g. ::ffff:1.2.3.4) to two 16-bit hex groups.
                let normalized = ip;
                const lastColon = stringLastIndexOf(ip, ":");
                if (lastColon !== -1 && stringIndexOf(ip, ".", lastColon + 1) !== -1) {
                    const tailParts = splitOnChar(stringSlice(ip, lastColon + 1), ".");
                    const octets = [];
                    for (let i = 0; i < tailParts.length; i++) {
                        defineDataProp(octets, i, Number(ownOpt(tailParts, i)));
                    }
                    const hi = reflectApplyIntrinsic(numberToString, (ownOpt(octets, 0) << 8) | ownOpt(octets, 1), [16]);
                    const lo = reflectApplyIntrinsic(numberToString, (ownOpt(octets, 2) << 8) | ownOpt(octets, 3), [16]);
                    normalized = `${stringSlice(ip, 0, lastColon)}:${hi}:${lo}`;
                }
                // Expand compressed IPv6 to 32 nibbles.
                const dc = stringIndexOf(normalized, "::");
                const leftText = dc === -1 ? normalized : stringSlice(normalized, 0, dc);
                const rightText = dc === -1 ? "" : stringSlice(normalized, dc + 2);
                const left = leftText.length > 0 ? splitOnChar(leftText, ":") : [];
                const right = dc !== -1 && rightText.length > 0 ? splitOnChar(rightText, ":") : [];
                const fill = 8 - (left.length + right.length);
                const groups = [];
                for (let i = 0; i < left.length; i++) defineDataProp(groups, groups.length, ownOpt(left, i));
                const fillCount = fill > 0 ? fill : 0;
                for (let i = 0; i < fillCount; i++) defineDataProp(groups, groups.length, "0");
                for (let i = 0; i < right.length; i++) defineDataProp(groups, groups.length, ownOpt(right, i));
                let hex = "";
                for (let i = 0; i < groups.length; i++) hex += pad4(ownOpt(groups, i));
                let reversedHex = "";
                for (let i = hex.length - 1; i >= 0; i--) {
                    reversedHex += (i === hex.length - 1 ? "" : ".") + stringSlice(hex, i, i + 1);
                }
                return `${reversedHex}.ip6.arpa`;
            }
            // NDNS-16: Node reports this as a plain `Error` with code
            // `EINVAL` (delivered via promise/callback, not thrown as a
            // TypeError from `reverse()`).
            throw makeNodeError(makeError, "EINVAL", `Invalid IP address: ${ip}`);
        }

        // Validates `new Resolver(options)` (NDNS-05). `-1` means
        // "default" for `timeout`/`maxTimeout`; `0` timeout also means
        // the 5 s default. The native ops receive the normalized values.
        function parseResolverOptions(options) {
            const parsed = { timeout: 5000, tries: 1, maxTimeout: 0 };
            if (options === undefined || options === null) return parsed;
            if (typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const timeout = ownOpt(options, "timeout");
            if (timeout !== undefined) {
                if (typeof timeout !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "timeout must be a number");
                }
                if (!numberIsInteger(timeout) || timeout < -1 || timeout > 2147483647) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "timeout must be a non-negative integer or -1");
                }
                parsed.timeout = timeout <= 0 ? 5000 : timeout;
            }
            const tries = ownOpt(options, "tries");
            if (tries !== undefined) {
                if (typeof tries !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "tries must be a number");
                }
                if (!numberIsInteger(tries) || tries < 1 || tries > 2147483647) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "tries must be a positive integer");
                }
                parsed.tries = tries;
            }
            const maxTimeout = ownOpt(options, "maxTimeout");
            if (maxTimeout !== undefined) {
                if (typeof maxTimeout !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "maxTimeout must be a number");
                }
                if (!numberIsInteger(maxTimeout) || maxTimeout < -1 || maxTimeout > 2147483647) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxTimeout must be a non-negative integer or -1");
                }
                parsed.maxTimeout = maxTimeout <= 0 ? 0 : maxTimeout;
            }
            return parsed;
        }

        // State is private so a forged own property (`r._servers = ...`)
        // can never redirect or cancel another resolver's queries.
        class ResolverBase {
            #timeout;
            #tries;
            #maxTimeout;
            #servers;
            #localIpv4;
            #localIpv6;
            #pendingQueries;

            constructor(options) {
                const parsed = parseResolverOptions(options);
                this.#timeout = parsed.timeout;
                this.#tries = parsed.tries;
                this.#maxTimeout = parsed.maxTimeout;
                this.#servers = null;
                this.#localIpv4 = undefined;
                this.#localIpv6 = undefined;
                this.#pendingQueries = [];
            }

            getServers() {
                return copyDnsArray(this.#servers ?? defaultServers);
            }

            setServers(servers) {
                this.#servers = validateDnsServers(servers);
            }

            setLocalAddress(ipv4, ipv6) {
                if (ipv4 !== undefined && ipv4 !== "" && netMod.isIP(ipv4) !== 4) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid IPv4 local address: ${ipv4}`);
                }
                if (ipv6 !== undefined && ipv6 !== "" && netMod.isIP(ipv6) !== 6) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_IP_ADDRESS", `Invalid IPv6 local address: ${ipv6}`);
                }
                this.#localIpv4 = ipv4 || undefined;
                this.#localIpv6 = ipv6 || undefined;
            }

            // NDNS-04: rejects only the queries in flight right now with
            // `ECANCELLED`; the resolver stays usable afterwards (Node
            // semantics). The native operation keeps running in the
            // background but its result is discarded here.
            cancel() {
                const pending = this.#pendingQueries;
                this.#pendingQueries = [];
                const error = makeNodeError(makeError, "ECANCELLED", "DNS query cancelled");
                for (let i = 0; i < pending.length; i++) {
                    const entry = ownOpt(pending, i);
                    // Abort the native operation too, so its socket and
                    // task do not linger until the query deadline.
                    if (typeof host.dnsCancelQuery === "function") {
                        try { host.dnsCancelQuery(entry.token); } catch { /* already settled */ }
                    }
                    entry.finish(error);
                }
            }

            _query(hostname, rrtype) {
                const name = assertString(hostname, "hostname");
                const servers = this.#servers ?? defaultServers;
                let localAddrs;
                if (this.#localIpv4 !== undefined || this.#localIpv6 !== undefined) {
                    localAddrs = nullProtoBag();
                    bagSet(localAddrs, "localIpv4", this.#localIpv4);
                    bagSet(localAddrs, "localIpv6", this.#localIpv6);
                }
                nextDnsQueryToken += 1;
                if (nextDnsQueryToken === 0 || nextDnsQueryToken > 0xffffffff) nextDnsQueryToken = 1;
                const token = nextDnsQueryToken;
                const queryOpts = nullProtoBag();
                bagSet(queryOpts, "timeoutMs", this.#timeout);
                bagSet(queryOpts, "tries", this.#tries);
                bagSet(queryOpts, "maxTimeoutMs", this.#maxTimeout);
                bagSet(queryOpts, "token", token);
                let native;
                try {
                    native = host.dnsUdpQuery(name, rrtype, servers, localAddrs, queryOpts);
                } catch (error) {
                    return shieldDnsPromise(bootPromiseReject(error));
                }
                const entry = { finish: null, token };
                const result = shieldDnsPromise(new Promise((resolve, reject) => {
                    let settled = false;
                    entry.finish = (error, value) => {
                        if (settled) return;
                        settled = true;
                        const pending = this.#pendingQueries;
                        let found = false;
                        const remaining = [];
                        for (let i = 0; i < pending.length; i++) {
                            const item = ownOpt(pending, i);
                            if (item === entry) {
                                found = true;
                            } else {
                                defineDataProp(remaining, remaining.length, item);
                            }
                        }
                        if (found) this.#pendingQueries = remaining;
                        if (error !== null && error !== undefined) reject(error);
                        else resolve(shieldDnsValue(value));
                    };
                }));
                defineDataProp(this.#pendingQueries, this.#pendingQueries.length, entry);
                thenDns(
                    native,
                    (rawRecords) => {
                        // Both engines' host wrappers return a null-proto
                        // { rows } envelope (never a bare Array).
                        let records = rawRecords;
                        if (records !== null && typeof records === "object" && !arrayIsArray(records)
                            && hasOwn(records, "rows")) {
                            records = ownOpt(records, "rows");
                        }
                        // TLSA certificate data arrives as a hex string
                        // over the JSON host boundary; Node exposes it as
                        // an `ArrayBuffer`. Only own-property records with
                        // an own certUsage field are materialized, so a
                        // polluted Object.prototype.certUsage is inert.
                        if ((rrtype === "TLSA" || rrtype === "ANY") && arrayIsArray(records)) {
                            const recLen = records.length;
                            for (let i = 0; i < recLen; i++) {
                                const record = ownOpt(records, i);
                                if (record === null || typeof record !== "object"
                                    || !hasOwn(record, "certUsage")) continue;
                                const data = ownOpt(record, "data");
                                if (typeof data === "string") {
                                    const byteLen = data.length >> 1;
                                    const bytes = new makeUint8Array(byteLen);
                                    let valid = data.length % 2 === 0;
                                    for (let b = 0; b < byteLen && valid; b++) {
                                        const hiCode = bootStringCharCodeAt(data, b * 2);
                                        const loCode = bootStringCharCodeAt(data, b * 2 + 1);
                                        const hi = hiCode >= 48 && hiCode <= 57 ? hiCode - 48
                                            : hiCode >= 65 && hiCode <= 70 ? hiCode - 55
                                            : hiCode >= 97 && hiCode <= 102 ? hiCode - 87 : -1;
                                        const lo = loCode >= 48 && loCode <= 57 ? loCode - 48
                                            : loCode >= 65 && loCode <= 70 ? loCode - 55
                                            : loCode >= 97 && loCode <= 102 ? loCode - 87 : -1;
                                        if (hi < 0 || lo < 0) valid = false;
                                        else bytes[b] = (hi << 4) | lo;
                                    }
                                    if (valid) defineDataProp(record, "data", taBufferOf(bytes));
                                } else if (arrayIsArray(data)) {
                                    const bytes = new makeUint8Array(data.length);
                                    for (let b = 0; b < data.length; b++) bytes[b] = ownOpt(data, b);
                                    defineDataProp(record, "data", taBufferOf(bytes));
                                }
                            }
                        }
                        entry.finish(null, records);
                    },
                    (error) => entry.finish(error ?? makeNodeError(makeError, "EIO", "DNS query failed")),
                );
                return result;
            }

            resolve4(hostname, options) {
                // Snapshot `ttl` synchronously (own property only) before
                // any async I/O, so prototype pollution cannot flip it.
                const wantTtl = options !== null && options !== undefined
                    ? Boolean(ownOpt(options, "ttl"))
                    : false;
                return thenDns(this._query(hostname, "A"), (records) => {
                    if (wantTtl) return shieldDnsValue(records);
                    const out = [];
                    const len = records.length;
                    for (let i = 0; i < len; i++) {
                        const r = ownOpt(records, i);
                        defineDataProp(out, i, typeof r === "string" ? r : (r !== null && typeof r === "object" ? ownOpt(r, "address") : r && r.address));
                    }
                    return shieldDnsValue(out);
                });
            }

            resolve6(hostname, options) {
                const wantTtl = options !== null && options !== undefined
                    ? Boolean(ownOpt(options, "ttl"))
                    : false;
                return thenDns(this._query(hostname, "AAAA"), (records) => {
                    if (wantTtl) return shieldDnsValue(records);
                    const out = [];
                    const len = records.length;
                    for (let i = 0; i < len; i++) {
                        const r = ownOpt(records, i);
                        defineDataProp(out, i, typeof r === "string" ? r : (r !== null && typeof r === "object" ? ownOpt(r, "address") : r && r.address));
                    }
                    return shieldDnsValue(out);
                });
            }

            resolveCaa(hostname) { return this._query(hostname, "CAA"); }
            resolveCname(hostname) { return this._query(hostname, "CNAME"); }
            resolveMx(hostname) { return this._query(hostname, "MX"); }
            resolveNaptr(hostname) { return this._query(hostname, "NAPTR"); }
            resolveNs(hostname) { return this._query(hostname, "NS"); }
            resolvePtr(hostname) { return this._query(hostname, "PTR"); }
            resolveSoa(hostname) {
                return thenDns(this._query(hostname, "SOA"), (recs) => shieldDnsValue(arrayIsArray(recs) ? ownOpt(recs, 0) : recs));
            }
            resolveSrv(hostname) { return this._query(hostname, "SRV"); }
            resolveTlsa(hostname) { return this._query(hostname, "TLSA"); }
            resolveTxt(hostname) { return this._query(hostname, "TXT"); }
            resolveAny(hostname) { return this._query(hostname, "ANY"); }
            reverse(ip) {
                let name;
                try {
                    name = ipToReversePtrName(ip);
                } catch (error) {
                    // Promises API: invalid IPs reject (NDNS-16). The
                    // callback resolver overrides this to throw sync.
                    return shieldDnsPromise(bootPromiseReject(error));
                }
                return this.resolvePtr(name);
            }

            resolve(hostname, rrtype = "A") {
                const t = stringToUpperCase(stringCoerce(rrtype));
                switch (t) {
                    case "A": return this.resolve4(hostname);
                    case "AAAA": return this.resolve6(hostname);
                    case "ANY": return this.resolveAny(hostname);
                    case "CAA": return this.resolveCaa(hostname);
                    case "CNAME": return this.resolveCname(hostname);
                    case "MX": return this.resolveMx(hostname);
                    case "NAPTR": return this.resolveNaptr(hostname);
                    case "NS": return this.resolveNs(hostname);
                    case "PTR": return this.resolvePtr(hostname);
                    case "SOA": return this.resolveSoa(hostname);
                    case "SRV": return this.resolveSrv(hostname);
                    case "TLSA": return this.resolveTlsa(hostname);
                    case "TXT": return this.resolveTxt(hostname);
                    default:
                        // NDNS-16: Node throws synchronously for an
                        // unknown rrtype in both APIs.
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `Unknown DNS rrtype: ${rrtype}`);
                }
            }
        }

        const defaultPromisesResolver = new ResolverBase();

        class PromisesResolver extends ResolverBase {}

        // NDNS-18: the promises surface carries only the error-string
        // constants (no ADDRCONFIG/V4MAPPED/ALL hint flags, matching Node).
        const { ADDRCONFIG: _addrconfig, V4MAPPED: _v4mapped, ALL: _all, ...DNS_PROMISES_CONSTANTS } = DNS_CONSTANTS;
        dnsPromisesMod = {
            ...DNS_PROMISES_CONSTANTS,
            Resolver: PromisesResolver,
            getDefaultResultOrder: getDefaultResultOrderFn,
            getServers: getServersFn,
            lookup: dnsLookupPromise,
            lookupService: dnsLookupServicePromise,
            resolve: (h, rrtype) => defaultPromisesResolver.resolve(h, rrtype),
            resolve4: (h, opts) => defaultPromisesResolver.resolve4(h, opts),
            resolve6: (h, opts) => defaultPromisesResolver.resolve6(h, opts),
            resolveAny: (h) => defaultPromisesResolver.resolveAny(h),
            resolveCaa: (h) => defaultPromisesResolver.resolveCaa(h),
            resolveCname: (h) => defaultPromisesResolver.resolveCname(h),
            resolveMx: (h) => defaultPromisesResolver.resolveMx(h),
            resolveNaptr: (h) => defaultPromisesResolver.resolveNaptr(h),
            resolveNs: (h) => defaultPromisesResolver.resolveNs(h),
            resolvePtr: (h) => defaultPromisesResolver.resolvePtr(h),
            resolveSoa: (h) => defaultPromisesResolver.resolveSoa(h),
            resolveSrv: (h) => defaultPromisesResolver.resolveSrv(h),
            resolveTlsa: (h) => defaultPromisesResolver.resolveTlsa(h),
            resolveTxt: (h) => defaultPromisesResolver.resolveTxt(h),
            reverse: (ip) => defaultPromisesResolver.reverse(ip),
            setDefaultResultOrder: setDefaultResultOrderFn,
            setServers: setServersFn,
        };
        // NDNS-18: no `promises` self-reference and no freezing, matching
        // Node's mutable module objects.

        function wrapDnsCallback(promise, callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            thenDns(
                promise,
                (res) => callback(null, res),
                (err) => callback(err),
            );
        }

        // Composition, NOT subclassing: `Object.getPrototypeOf(dns.Resolver)`
        // must never leak the Promise-returning ResolverBase surface when
        // `node:dns/promises` is blocked. The base instance is private.
        class CallbackResolver {
            #base;

            constructor(options) {
                this.#base = new ResolverBase(options);
            }

            getServers() { return this.#base.getServers(); }
            setServers(servers) { this.#base.setServers(servers); }
            setLocalAddress(ipv4, ipv6) { this.#base.setLocalAddress(ipv4, ipv6); }
            cancel() { this.#base.cancel(); }

            resolve(hostname, rrtypeOrCb, maybeCb) {
                let rrtype = "A";
                let cb = maybeCb;
                if (typeof rrtypeOrCb === "function") cb = rrtypeOrCb;
                else if (rrtypeOrCb !== undefined) rrtype = rrtypeOrCb;
                wrapDnsCallback(this.#base.resolve(hostname, rrtype), cb);
            }
            resolve4(hostname, optsOrCb, maybeCb) {
                const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
                const opts = typeof optsOrCb === "function" ? undefined : optsOrCb;
                wrapDnsCallback(this.#base.resolve4(hostname, opts), cb);
            }
            resolve6(hostname, optsOrCb, maybeCb) {
                const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
                const opts = typeof optsOrCb === "function" ? undefined : optsOrCb;
                wrapDnsCallback(this.#base.resolve6(hostname, opts), cb);
            }
            resolveAny(h, cb) { wrapDnsCallback(this.#base.resolveAny(h), cb); }
            resolveCaa(h, cb) { wrapDnsCallback(this.#base.resolveCaa(h), cb); }
            resolveCname(h, cb) { wrapDnsCallback(this.#base.resolveCname(h), cb); }
            resolveMx(h, cb) { wrapDnsCallback(this.#base.resolveMx(h), cb); }
            resolveNaptr(h, cb) { wrapDnsCallback(this.#base.resolveNaptr(h), cb); }
            resolveNs(h, cb) { wrapDnsCallback(this.#base.resolveNs(h), cb); }
            resolvePtr(h, cb) { wrapDnsCallback(this.#base.resolvePtr(h), cb); }
            resolveSoa(h, cb) { wrapDnsCallback(this.#base.resolveSoa(h), cb); }
            resolveSrv(h, cb) { wrapDnsCallback(this.#base.resolveSrv(h), cb); }
            resolveTlsa(h, cb) { wrapDnsCallback(this.#base.resolveTlsa(h), cb); }
            resolveTxt(h, cb) { wrapDnsCallback(this.#base.resolveTxt(h), cb); }
            reverse(ip, cb) {
                // Callback API: invalid IPs throw synchronously (NDNS-16);
                // `ipToReversePtrName` evaluates before `wrapDnsCallback`.
                wrapDnsCallback(this.#base.resolvePtr(ipToReversePtrName(ip)), cb);
            }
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
            thenDns(
                dnsLookupPromise(hostname, options),
                (res) => {
                    if (arrayIsArray(res)) cb(null, res);
                    else cb(null, ownOpt(res, "address"), ownOpt(res, "family"));
                },
                (err) => cb(err),
            );
        }

        function lookupServiceCb(address, port, cb) {
            if (typeof cb !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            thenDns(
                dnsLookupServicePromise(address, port),
                (res) => cb(null, ownOpt(res, "hostname"), ownOpt(res, "service")),
                (err) => cb(err),
            );
        }

        // NDNS-03: blocking only `node:dns/promises` must not leak the
        // promises surface through the parent module's `promises`
        // property (blocking `node:dns` itself is enforced by the
        // loaders' parent-prefix policy and never reaches this factory).
        const dnsPromisesBlocked = typeof isBuiltinBlocked === "function"
            && isBuiltinBlocked("node:dns/promises");
        dnsMod = {
            ...DNS_CONSTANTS,
            Resolver: CallbackResolver,
            getDefaultResultOrder: getDefaultResultOrderFn,
            getServers: getServersFn,
            lookup: lookupCb,
            lookupService: lookupServiceCb,
            promises: dnsPromisesBlocked ? undefined : dnsPromisesMod,
            resolve: (h, r, c) => defaultCbResolver.resolve(h, r, c),
            resolve4: (h, o, c) => defaultCbResolver.resolve4(h, o, c),
            resolve6: (h, o, c) => defaultCbResolver.resolve6(h, o, c),
            resolveAny: (h, c) => defaultCbResolver.resolveAny(h, c),
            resolveCaa: (h, c) => defaultCbResolver.resolveCaa(h, c),
            resolveCname: (h, c) => defaultCbResolver.resolveCname(h, c),
            resolveMx: (h, c) => defaultCbResolver.resolveMx(h, c),
            resolveNaptr: (h, c) => defaultCbResolver.resolveNaptr(h, c),
            resolveNs: (h, c) => defaultCbResolver.resolveNs(h, c),
            resolvePtr: (h, c) => defaultCbResolver.resolvePtr(h, c),
            resolveSoa: (h, c) => defaultCbResolver.resolveSoa(h, c),
            resolveSrv: (h, c) => defaultCbResolver.resolveSrv(h, c),
            resolveTlsa: (h, c) => defaultCbResolver.resolveTlsa(h, c),
            resolveTxt: (h, c) => defaultCbResolver.resolveTxt(h, c),
            reverse: (ip, c) => defaultCbResolver.reverse(ip, c),
            setDefaultResultOrder: setDefaultResultOrderFn,
            setServers: setServersFn,
        };
    }
