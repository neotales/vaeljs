    function createUrl(urlParse, urlUpdate) {
        const urlState = new makeWeakMap();
        const searchParamsState = new makeWeakMap();

        function urlError(message) {
            return encodingError(makeTypeError, "ERR_INVALID_URL", message);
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

        function encodeFormComponent(str) {
            return stringReplace(
                stringReplace(bootEncodeURIComponent(str), /%20/g, "+"),
                /[!'()~*]/g,
                (c) => `%${stringToUpperCase(numberToString(stringCharCodeAt(c, 0), 16))}`
            );
        }

        function decodeFormComponent(str) {
            return bootDecodeURIComponent(stringReplace(str, /\+/g, " "));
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
            const next = urlUpdate(st.parsed.href, component, stringCoerce(value));
            st.parsed = next;
            if (component === "search" || component === "href") {
                const pState = getSearchParamsState(st.searchParams);
                if (pState) pState.entries = parseQueryPairs(next.search);
            }
        }

        function syncUrlFromParams(url) {
            const st = getUrlState(url);
            const pState = getSearchParamsState(st.searchParams);
            const serialized = pState ? serializeEntries(pState.entries) : "";
            const next = urlUpdate(st.parsed.href, "search", serialized ? `?${serialized}` : "");
            st.parsed = next;
        }

        function notifyOwner(state) {
            if (state.owner !== null) {
                syncUrlFromParams(state.owner);
            }
        }

        function readPairTuple(pair) {
            if (pair === null || (typeof pair !== "object" && typeof pair !== "function")) {
                throw new makeTypeError("URLSearchParams iterable elements must be [name, value] pairs");
            }
            if (arrayIsArray(pair) && !hasOwn(pair, symbolIterator)) {
                if (pair.length !== 2) {
                    throw new makeTypeError("URLSearchParams iterable elements must have length 2");
                }
                return [stringCoerce(pair[0]), stringCoerce(pair[1])];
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
            return [stringCoerce(arr[0]), stringCoerce(arr[1])];
        }

        class URLSearchParams {
            constructor(init = "") {
                const state = { __proto__: null, entries: [], owner: null };
                weakMapSet(searchParamsState, this, state);
                if (init === undefined || init === null || init === "") {
                    return;
                }
                if (typeof init === "string") {
                    state.entries = parseQueryPairs(init);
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
                        const pair = init[i];
                        if (!arrayIsArray(pair) || pair.length !== 2) {
                            throw new makeTypeError("URLSearchParams sequence initializer elements must be [name, value] pairs");
                        }
                        pushEntry(state.entries, stringCoerce(pair[0]), stringCoerce(pair[1]));
                    }
                    return;
                }
                if (typeof init === "object") {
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
                            pushEntry(state.entries, stringCoerce(key), stringCoerce(init[key]));
                        }
                    }
                    return;
                }
                state.entries = parseQueryPairs(stringCoerce(init));
            }

            get size() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                return state.entries.length;
            }

            append(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                pushEntry(state.entries, stringCoerce(name), stringCoerce(value));
                notifyOwner(state);
            }

            delete(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                const key = stringCoerce(name);
                const next = [];
                if (value === undefined) {
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (pair[0] !== key) defineDataProp(next, next.length, pair);
                    }
                } else {
                    const val = stringCoerce(value);
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (!(pair[0] === key && pair[1] === val)) defineDataProp(next, next.length, pair);
                    }
                }
                state.entries = next;
                notifyOwner(state);
            }

            get(name) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                const key = stringCoerce(name);
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key) return pair[1];
                }
                return null;
            }

            getAll(name) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                const key = stringCoerce(name);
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
                const key = stringCoerce(name);
                if (value === undefined) {
                    for (let i = 0; i < state.entries.length; i += 1) {
                        if (state.entries[i][0] === key) return true;
                    }
                    return false;
                }
                const val = stringCoerce(value);
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key && pair[1] === val) return true;
                }
                return false;
            }

            set(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                const key = stringCoerce(name);
                const val = stringCoerce(value);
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
                state.entries = next;
                notifyOwner(state);
            }

            sort() {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                state.entries = stableSortPairs(state.entries);
                notifyOwner(state);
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
                const rawInput = stringCoerce(input);
                const rawBase = base === undefined ? undefined : stringCoerce(base);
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
                if (arguments.length < 1) return false;
                try {
                    urlParse(stringCoerce(input), base === undefined ? undefined : stringCoerce(base));
                    return true;
                } catch {
                    return false;
                }
            }

            static parse(input, base) {
                if (arguments.length < 1) return null;
                try {
                    return new URL(input, base);
                } catch {
                    return null;
                }
            }
        }

        return { URL, URLSearchParams, getSearchParamsEntries };
    }
