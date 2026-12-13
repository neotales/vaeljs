    function createUrl(urlParse, urlUpdate) {
        const urlState = new makeWeakMap();
        const searchParamsState = new makeWeakMap();
        const hexUpper = "0123456789ABCDEF";

        function urlError(message) {
            return encodingError(makeTypeError, "ERR_INVALID_URL", message);
        }

        function toUsvString(val) {
            const str = typeof val === "string" ? val : `${val}`;
            const len = str.length;
            let out = "";
            let chunkStart = 0;
            for (let i = 0; i < len; i += 1) {
                const code = stringCharCodeAt(str, i);
                if (code < 0xd800 || code > 0xdfff) continue;
                if (code <= 0xdbff && i + 1 < len) {
                    const next = stringCharCodeAt(str, i + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        i += 1;
                        continue;
                    }
                }
                out += stringSlice(str, chunkStart, i) + "\ufffd";
                chunkStart = i + 1;
            }
            if (chunkStart === 0) return str;
            return out + stringSlice(str, chunkStart);
        }

        function getUrlState(url) {
            const st = url !== null && typeof url === "object" ? weakMapGet(urlState, url) : undefined;
            if (!st) throw new makeTypeError("Illegal invocation");
            return st;
        }

        function getSearchParamsState(params) {
            return params !== null && typeof params === "object" ? weakMapGet(searchParamsState, params) : undefined;
        }

        function getSearchParamsEntries(params) {
            const st = getSearchParamsState(params);
            return st ? st.entries : null;
        }

        function pushEntry(entries, name, value) {
            const pair = [];
            defineDataProp(pair, 0, name);
            defineDataProp(pair, 1, value);
            defineDataProp(entries, entries.length, pair);
        }

        function stableSortPairs(entries) {
            const len = entries.length;
            if (len <= 1) return entries;
            let src = entries;
            for (let width = 1; width < len; width *= 2) {
                const dst = [];
                for (let start = 0; start < len; start += 2 * width) {
                    const mid = start + width < len ? start + width : len;
                    const end = start + 2 * width < len ? start + 2 * width : len;
                    let i = start;
                    let j = mid;
                    while (i < mid && j < end) {
                        if (src[i][0] <= src[j][0]) {
                            defineDataProp(dst, dst.length, src[i++]);
                        } else {
                            defineDataProp(dst, dst.length, src[j++]);
                        }
                    }
                    while (i < mid) defineDataProp(dst, dst.length, src[i++]);
                    while (j < end) defineDataProp(dst, dst.length, src[j++]);
                }
                src = dst;
            }
            return src;
        }

        function encodeByteHex(byte) {
            return `%${hexUpper[byte >> 4]}${hexUpper[byte & 0x0f]}`;
        }

        function isUrlencodedUnescaped(ch) {
            return ch === 0x2a || ch === 0x2d || ch === 0x2e || ch === 0x5f
                || (ch >= 0x30 && ch <= 0x39)
                || (ch >= 0x41 && ch <= 0x5a)
                || (ch >= 0x61 && ch <= 0x7a);
        }

        function encodeFormComponent(str) {
            const len = str.length;
            let out = "";
            let chunkStart = 0;
            for (let i = 0; i < len; i += 1) {
                const ch = stringCharCodeAt(str, i);
                if (isUrlencodedUnescaped(ch)) continue;
                if (chunkStart < i) out += stringSlice(str, chunkStart, i);
                if (ch === 0x20) {
                    out += "+";
                } else if (ch <= 0x7f) {
                    out += encodeByteHex(ch);
                } else if (ch >= 0xd800 && ch <= 0xdbff && i + 1 < len) {
                    const lo = stringCharCodeAt(str, i + 1);
                    if (lo >= 0xdc00 && lo <= 0xdfff) {
                        const cp = 0x10000 + (((ch - 0xd800) << 10) | (lo - 0xdc00));
                        out += encodeByteHex(0xf0 | (cp >> 18))
                            + encodeByteHex(0x80 | ((cp >> 12) & 0x3f))
                            + encodeByteHex(0x80 | ((cp >> 6) & 0x3f))
                            + encodeByteHex(0x80 | (cp & 0x3f));
                        i += 1;
                    } else {
                        out += "%EF%BF%BD";
                    }
                } else if (ch >= 0xd800 && ch <= 0xdfff) {
                    out += "%EF%BF%BD";
                } else if (ch <= 0x7ff) {
                    out += encodeByteHex(0xc0 | (ch >> 6))
                        + encodeByteHex(0x80 | (ch & 0x3f));
                } else {
                    out += encodeByteHex(0xe0 | (ch >> 12))
                        + encodeByteHex(0x80 | ((ch >> 6) & 0x3f))
                        + encodeByteHex(0x80 | (ch & 0x3f));
                }
                chunkStart = i + 1;
            }
            if (chunkStart === 0) return str;
            if (chunkStart < len) out += stringSlice(str, chunkStart);
            return out;
        }

        function hexDigit(ch) {
            if (ch >= 0x30 && ch <= 0x39) return ch - 0x30;
            if (ch >= 0x41 && ch <= 0x46) return ch - 0x41 + 10;
            if (ch >= 0x61 && ch <= 0x66) return ch - 0x61 + 10;
            return -1;
        }

        function decodeFormComponent(str) {
            if (stringIndexOf(str, "%") === -1) {
                if (stringIndexOf(str, "+") === -1) return str;
                let out = "";
                let start = 0;
                while (start <= str.length) {
                    const plus = stringIndexOf(str, "+", start);
                    if (plus === -1) {
                        out += stringSlice(str, start);
                        break;
                    }
                    out += stringSlice(str, start, plus) + " ";
                    start = plus + 1;
                }
                return out;
            }

            let out = "";
            let codePoint = 0;
            let bytesSeen = 0;
            let bytesNeeded = 0;
            let lowerBoundary = 0x80;
            let upperBoundary = 0xbf;

            function pushByte(byte) {
                while (true) {
                    if (bytesNeeded === 0) {
                        if (byte <= 0x7f) {
                            out += stringFromCharCode(byte);
                            return;
                        }
                        if (byte >= 0xc2 && byte <= 0xdf) {
                            bytesNeeded = 1;
                            codePoint = byte & 0x1f;
                        } else if (byte >= 0xe0 && byte <= 0xef) {
                            if (byte === 0xe0) lowerBoundary = 0xa0;
                            else if (byte === 0xed) upperBoundary = 0x9f;
                            bytesNeeded = 2;
                            codePoint = byte & 0x0f;
                        } else if (byte >= 0xf0 && byte <= 0xf4) {
                            if (byte === 0xf0) lowerBoundary = 0x90;
                            else if (byte === 0xf4) upperBoundary = 0x8f;
                            bytesNeeded = 3;
                            codePoint = byte & 0x07;
                        } else {
                            out += "\ufffd";
                        }
                        return;
                    }
                    if (byte < lowerBoundary || byte > upperBoundary) {
                        codePoint = 0;
                        bytesNeeded = 0;
                        bytesSeen = 0;
                        lowerBoundary = 0x80;
                        upperBoundary = 0xbf;
                        out += "\ufffd";
                        continue;
                    }
                    lowerBoundary = 0x80;
                    upperBoundary = 0xbf;
                    codePoint = (codePoint << 6) | (byte & 0x3f);
                    bytesSeen += 1;
                    if (bytesSeen !== bytesNeeded) return;
                    const cp = codePoint;
                    codePoint = 0;
                    bytesNeeded = 0;
                    bytesSeen = 0;
                    if (cp <= 0xffff) {
                        out += stringFromCharCode(cp);
                    } else {
                        const shifted = cp - 0x10000;
                        out += stringFromCharCode(0xd800 | (shifted >> 10), 0xdc00 | (shifted & 0x3ff));
                    }
                    return;
                }
            }

            const len = str.length;
            for (let i = 0; i < len; i += 1) {
                const ch = stringCharCodeAt(str, i);
                if (ch === 0x2b) {
                    pushByte(0x20);
                } else if (ch === 0x25 && i + 2 < len) {
                    const h1 = hexDigit(stringCharCodeAt(str, i + 1));
                    const h2 = hexDigit(stringCharCodeAt(str, i + 2));
                    if (h1 !== -1 && h2 !== -1) {
                        pushByte((h1 << 4) | h2);
                        i += 2;
                    } else {
                        pushByte(0x25);
                    }
                } else if (ch <= 0x7f) {
                    pushByte(ch);
                } else if (ch >= 0xd800 && ch <= 0xdbff && i + 1 < len) {
                    const lo = stringCharCodeAt(str, i + 1);
                    if (lo >= 0xdc00 && lo <= 0xdfff) {
                        const cp = 0x10000 + (((ch - 0xd800) << 10) | (lo - 0xdc00));
                        pushByte(0xf0 | (cp >> 18));
                        pushByte(0x80 | ((cp >> 12) & 0x3f));
                        pushByte(0x80 | ((cp >> 6) & 0x3f));
                        pushByte(0x80 | (cp & 0x3f));
                        i += 1;
                    } else {
                        pushByte(0xef);
                        pushByte(0xbf);
                        pushByte(0xbd);
                    }
                } else if (ch >= 0xd800 && ch <= 0xdfff) {
                    pushByte(0xef);
                    pushByte(0xbf);
                    pushByte(0xbd);
                } else if (ch <= 0x7ff) {
                    pushByte(0xc0 | (ch >> 6));
                    pushByte(0x80 | (ch & 0x3f));
                } else {
                    pushByte(0xe0 | (ch >> 12));
                    pushByte(0x80 | ((ch >> 6) & 0x3f));
                    pushByte(0x80 | (ch & 0x3f));
                }
            }
            if (bytesNeeded !== 0) {
                out += "\ufffd";
            }
            return out;
        }

        function parseQueryPairs(query) {
            const pairs = [];
            if (!query) return pairs;
            const raw = stringStartsWith(query, "?") ? stringSlice(query, 1) : query;
            if (!raw) return pairs;
            let start = 0;
            while (start < raw.length) {
                let amp = stringIndexOf(raw, "&", start);
                if (amp === -1) amp = raw.length;
                const part = stringSlice(raw, start, amp);
                start = amp + 1;
                if (part === "") continue;
                const eq = stringIndexOf(part, "=");
                if (eq === -1) {
                    pushEntry(pairs, decodeFormComponent(part), "");
                } else {
                    pushEntry(
                        pairs,
                        decodeFormComponent(stringSlice(part, 0, eq)),
                        decodeFormComponent(stringSlice(part, eq + 1))
                    );
                }
            }
            return pairs;
        }

        function serializeEntries(entries) {
            let out = "";
            for (let i = 0; i < entries.length; i += 1) {
                if (i > 0) out += "&";
                const pair = entries[i];
                out += `${encodeFormComponent(pair[0])}=${encodeFormComponent(pair[1])}`;
            }
            return out;
        }

        function updateUrlState(url, component, value) {
            const st = getUrlState(url);
            const raw = toUsvString(value);
            const next = urlUpdate(st.parsed.href, component, raw);
            if (component === "search" || component === "href") {
                const nextPairs = parseQueryPairs(next.search);
                st.parsed = next;
                const pState = getSearchParamsState(st.searchParams);
                if (pState) pState.entries = nextPairs;
            } else {
                st.parsed = next;
            }
        }

        function syncAndCommitEntries(state, nextEntries) {
            if (state.owner !== null) {
                const owner = getUrlState(state.owner);
                const serialized = serializeEntries(nextEntries);
                owner.parsed = urlUpdate(owner.parsed.href, "search", serialized ? `?${serialized}` : "");
            }
            state.entries = nextEntries;
        }

        function readPairTuple(pair) {
            if (pair === null || (typeof pair !== "object" && typeof pair !== "function")) {
                throw new makeTypeError("URLSearchParams iterable elements must be [name, value] pairs");
            }
            if (arrayIsArray(pair) && !hasOwn(pair, symbolIterator)) {
                if (pair.length !== 2) {
                    throw new makeTypeError("URLSearchParams iterable elements must have length 2");
                }
                return [toUsvString(pair[0]), toUsvString(pair[1])];
            }
            const pairIter = pair[symbolIterator];
            if (typeof pairIter !== "function") {
                throw new makeTypeError("URLSearchParams iterable elements must be [name, value] pairs");
            }
            const arr = [];
            const it = reflectApplyIntrinsic(pairIter, pair, []);
            for (let step = it.next(); !step.done; step = it.next()) {
                defineDataProp(arr, arr.length, step.value);
                if (arr.length > 2) break;
            }
            if (arr.length !== 2) {
                throw new makeTypeError("URLSearchParams iterable elements must have length 2");
            }
            return [toUsvString(arr[0]), toUsvString(arr[1])];
        }

        class URLSearchParams {
            constructor(init = "") {
                const state = { __proto__: null, entries: [], owner: null };
                weakMapSet(searchParamsState, this, state);
                if (init === undefined || init === "") {
                    return;
                }
                if (typeof init === "string") {
                    state.entries = parseQueryPairs(toUsvString(init));
                    return;
                }
                const otherEntries = getSearchParamsEntries(init);
                if (otherEntries !== null) {
                    for (let i = 0; i < otherEntries.length; i += 1) {
                        const pair = otherEntries[i];
                        pushEntry(state.entries, pair[0], pair[1]);
                    }
                    return;
                }
                if (arrayIsArray(init) && !hasOwn(init, symbolIterator)) {
                    for (let i = 0; i < init.length; i += 1) {
                        const tuple = readPairTuple(init[i]);
                        pushEntry(state.entries, tuple[0], tuple[1]);
                    }
                    return;
                }
                if (typeof init === "object" && init !== null) {
                    const iter = init[symbolIterator];
                    if (iter !== undefined && iter !== null) {
                        if (typeof iter !== "function") {
                            throw new makeTypeError("URLSearchParams initializer is not iterable");
                        }
                        const it = reflectApplyIntrinsic(iter, init, []);
                        for (let step = it.next(); !step.done; step = it.next()) {
                            const tuple = readPairTuple(step.value);
                            pushEntry(state.entries, tuple[0], tuple[1]);
                        }
                    } else {
                        const keys = objectKeys(init);
                        for (let i = 0; i < keys.length; i += 1) {
                            const key = keys[i];
                            pushEntry(state.entries, toUsvString(key), toUsvString(init[key]));
                        }
                    }
                    return;
                }
                state.entries = parseQueryPairs(toUsvString(init));
            }

            get size() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                return state.entries.length;
            }

            append(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 2) {
                    throw new makeTypeError("URLSearchParams.append requires 2 arguments");
                }
                const key = toUsvString(name);
                const val = toUsvString(value);
                if (state.owner !== null) {
                    const owner = getUrlState(state.owner);
                    const cur = serializeEntries(state.entries);
                    const pairStr = `${encodeFormComponent(key)}=${encodeFormComponent(val)}`;
                    const serialized = cur ? `${cur}&${pairStr}` : pairStr;
                    owner.parsed = urlUpdate(owner.parsed.href, "search", `?${serialized}`);
                }
                pushEntry(state.entries, key, val);
            }

            delete(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 1) {
                    throw new makeTypeError("URLSearchParams.delete requires at least 1 argument");
                }
                const key = toUsvString(name);
                const next = [];
                if (value === undefined) {
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (pair[0] !== key) defineDataProp(next, next.length, pair);
                    }
                } else {
                    const val = toUsvString(value);
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (!(pair[0] === key && pair[1] === val)) defineDataProp(next, next.length, pair);
                    }
                }
                syncAndCommitEntries(state, next);
            }

            get(name) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 1) {
                    throw new makeTypeError("URLSearchParams.get requires 1 argument");
                }
                const key = toUsvString(name);
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key) return pair[1];
                }
                return null;
            }

            getAll(name) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 1) {
                    throw new makeTypeError("URLSearchParams.getAll requires 1 argument");
                }
                const key = toUsvString(name);
                const out = [];
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key) defineDataProp(out, out.length, pair[1]);
                }
                return out;
            }

            has(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 1) {
                    throw new makeTypeError("URLSearchParams.has requires at least 1 argument");
                }
                const key = toUsvString(name);
                if (value === undefined) {
                    for (let i = 0; i < state.entries.length; i += 1) {
                        if (state.entries[i][0] === key) return true;
                    }
                    return false;
                }
                const val = toUsvString(value);
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key && pair[1] === val) return true;
                }
                return false;
            }

            set(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 2) {
                    throw new makeTypeError("URLSearchParams.set requires 2 arguments");
                }
                const key = toUsvString(name);
                const val = toUsvString(value);
                let replaced = false;
                const next = [];
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key) {
                        if (!replaced) {
                            pushEntry(next, key, val);
                            replaced = true;
                        }
                    } else {
                        defineDataProp(next, next.length, pair);
                    }
                }
                if (!replaced) pushEntry(next, key, val);
                syncAndCommitEntries(state, next);
            }

            sort() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                const sorted = stableSortPairs(state.entries);
                syncAndCommitEntries(state, sorted);
            }

            *keys() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                for (let i = 0; i < state.entries.length; i += 1) yield state.entries[i][0];
            }

            *values() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                for (let i = 0; i < state.entries.length; i += 1) yield state.entries[i][1];
            }

            *entries() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    yield [pair[0], pair[1]];
                }
            }

            forEach(callback, thisArg) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (typeof callback !== "function") {
                    throw new makeTypeError("callback must be a function");
                }
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    reflectApplyIntrinsic(callback, thisArg, [pair[1], pair[0], this]);
                }
            }

            toString() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                return serializeEntries(state.entries);
            }
        }

        objectDefineProperty(URLSearchParams.prototype, symbolIterator, {
            __proto__: null,
            value: URLSearchParams.prototype.entries,
            writable: true,
            enumerable: false,
            configurable: true,
        });

        class URL {
            constructor(input, base) {
                if (arguments.length < 1) {
                    throw urlError("URL constructor requires at least 1 argument");
                }
                const rawInput = toUsvString(input);
                const rawBase = base === undefined ? undefined : toUsvString(base);
                const parsed = urlParse(rawInput, rawBase);
                const params = new URLSearchParams(parsed.search);
                const pState = getSearchParamsState(params);
                if (pState) pState.owner = this;
                weakMapSet(urlState, this, { __proto__: null, parsed, searchParams: params });
            }

            get href() { return getUrlState(this).parsed.href; }
            set href(val) { updateUrlState(this, "href", val); }

            get origin() { return getUrlState(this).parsed.origin; }

            get protocol() { return getUrlState(this).parsed.protocol; }
            set protocol(val) { updateUrlState(this, "protocol", val); }

            get username() { return getUrlState(this).parsed.username; }
            set username(val) { updateUrlState(this, "username", val); }

            get password() { return getUrlState(this).parsed.password; }
            set password(val) { updateUrlState(this, "password", val); }

            get host() { return getUrlState(this).parsed.host; }
            set host(val) { updateUrlState(this, "host", val); }

            get hostname() { return getUrlState(this).parsed.hostname; }
            set hostname(val) { updateUrlState(this, "hostname", val); }

            get port() { return getUrlState(this).parsed.port; }
            set port(val) { updateUrlState(this, "port", val); }

            get pathname() { return getUrlState(this).parsed.pathname; }
            set pathname(val) { updateUrlState(this, "pathname", val); }

            get search() { return getUrlState(this).parsed.search; }
            set search(val) { updateUrlState(this, "search", val); }

            get searchParams() { return getUrlState(this).searchParams; }

            get hash() { return getUrlState(this).parsed.hash; }
            set hash(val) { updateUrlState(this, "hash", val); }

            toString() { return getUrlState(this).parsed.href; }
            toJSON() { return getUrlState(this).parsed.href; }

            static canParse(input, base) {
                if (arguments.length < 1) {
                    throw new makeTypeError("URL.canParse requires at least 1 argument");
                }
                const rawInput = toUsvString(input);
                const rawBase = base === undefined ? undefined : toUsvString(base);
                try {
                    urlParse(rawInput, rawBase);
                    return true;
                } catch {
                    return false;
                }
            }

            static parse(input, base) {
                if (arguments.length < 1) {
                    throw new makeTypeError("URL.parse requires at least 1 argument");
                }
                const rawInput = toUsvString(input);
                const rawBase = base === undefined ? undefined : toUsvString(base);
                try {
                    return new URL(rawInput, rawBase);
                } catch {
                    return null;
                }
            }
        }

        return { URL, URLSearchParams, getSearchParamsEntries };
    }
