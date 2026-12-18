    function createUrl(urlParse, urlUpdate) {
        const urlState = new makeWeakMap();
        const searchParamsState = new makeWeakMap();
        const hexUpper = "0123456789ABCDEF";
        // Standalone `URLSearchParams` budgets and the pre-scan string
        // gate for `toUsvString` (16 MiB aggregate / 65536 entries).
        const MAX_USV_STRING_LENGTH = 16 * 1024 * 1024;
        const MAX_PARAMS_ENTRIES = 65536;
        const MAX_PARAMS_BYTES = 16 * 1024 * 1024;
        const MAX_OBJECT_URLS = 8192;
        const MAX_OBJECT_URL_BYTES = 128 * 1024 * 1024;

        function urlError(message) {
            return encodingError(makeTypeError, "ERR_INVALID_URL", message);
        }

        function paramsRangeError() {
            return encodingError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "URLSearchParams exceeds maximum size",
            );
        }

        function toUsvString(val) {
            const str = typeof val === "string" ? val : `${val}`;
            const len = str.length;
            // Length gate BEFORE the UTF-16 surrogate scan below.
            if (len > MAX_USV_STRING_LENGTH) {
                throw encodingError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "string exceeds maximum length",
                );
            }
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

        // UTF-8 byte length per UTF-16 code unit (surrogate pair = 4,
        // lone surrogate = U+FFFD = 3). Boot-safe: only the captured
        // `stringCharCodeAt` intrinsic is used.
        function utf8ByteLength(str) {
            let bytes = 0;
            const len = str.length;
            for (let i = 0; i < len; i += 1) {
                const code = stringCharCodeAt(str, i);
                if (code < 0x80) {
                    bytes += 1;
                } else if (code < 0x800) {
                    bytes += 2;
                } else if (code >= 0xd800 && code <= 0xdbff) {
                    if (i + 1 < len) {
                        const next = stringCharCodeAt(str, i + 1);
                        if (next >= 0xdc00 && next <= 0xdfff) {
                            bytes += 4;
                            i += 1;
                            continue;
                        }
                    }
                    bytes += 3;
                } else {
                    bytes += 3;
                }
            }
            return bytes;
        }

        function entryBytes(name, value) {
            return utf8ByteLength(name) + utf8ByteLength(value);
        }

        // `budget` (a params state or a fresh `{ bytes: 0 }` tracker)
        // is charged incrementally *before* anything is pushed, so an
        // Array/iterable/record initializer or a long `append` chain
        // is rejected as soon as the cumulative UTF-8 size crosses the
        // cap instead of after materializing every entry.
        function pushEntry(entries, name, value, budget) {
            if (entries.length >= MAX_PARAMS_ENTRIES) throw paramsRangeError();
            if (budget) {
                const add = entryBytes(name, value);
                if (budget.bytes + add > MAX_PARAMS_BYTES) throw paramsRangeError();
                budget.bytes += add;
            }
            const pair = [];
            defineDataProp(pair, 0, name);
            defineDataProp(pair, 1, value);
            defineDataProp(entries, entries.length, pair);
        }

        function pushPair(entries, pair, budget) {
            if (entries.length >= MAX_PARAMS_ENTRIES) throw paramsRangeError();
            if (budget) {
                const add = entryBytes(pair[0], pair[1]);
                if (budget.bytes + add > MAX_PARAMS_BYTES) throw paramsRangeError();
                budget.bytes += add;
            }
            defineDataProp(entries, entries.length, pair);
        }

        function paramsEntriesBytes(entries) {
            let total = 0;
            for (let i = 0; i < entries.length; i += 1) {
                total += entryBytes(entries[i][0], entries[i][1]);
                if (total > MAX_PARAMS_BYTES) return total;
            }
            return total;
        }

        function assertParamsBudget(entries) {
            if (entries.length > MAX_PARAMS_ENTRIES || paramsEntriesBytes(entries) > MAX_PARAMS_BYTES) {
                throw paramsRangeError();
            }
        }

        function finishParamsState(state) {
            state.bytes = paramsEntriesBytes(state.entries);
            if (state.entries.length > MAX_PARAMS_ENTRIES || state.bytes > MAX_PARAMS_BYTES) {
                throw paramsRangeError();
            }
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
            const budget = { bytes: 0 };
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
                    pushEntry(pairs, decodeFormComponent(part), "", budget);
                } else {
                    pushEntry(
                        pairs,
                        decodeFormComponent(stringSlice(part, 0, eq)),
                        decodeFormComponent(stringSlice(part, eq + 1)),
                        budget
                    );
                }
            }
            assertParamsBudget(pairs);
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

        // Canonicality: `url.search` matches the form-encoded
        // serialization of the decoded entries exactly (e.g. `a=+`, not
        // the preserved `a=%20`). Owned appends may reuse the serialized
        // search only while canonical; otherwise they re-serialize the
        // full entry list so `url.search` always equals
        // `?${url.searchParams.toString()}` after a mutation.
        function isCanonicalSearch(search, entries) {
            const raw = stringStartsWith(search, "?") ? stringSlice(search, 1) : search;
            return serializeEntries(entries) === raw;
        }

        function updateUrlState(url, component, value) {
            const st = getUrlState(url);
            const raw = toUsvString(value);
            const next = urlUpdate(st.parsed.href, component, raw);
            if (component === "search" || component === "href") {
                const nextPairs = parseQueryPairs(next.search);
                st.parsed = next;
                const pState = getSearchParamsState(st.searchParams);
                if (pState) {
                    pState.entries = nextPairs;
                    pState.bytes = paramsEntriesBytes(nextPairs);
                    pState.canonical = isCanonicalSearch(next.search, nextPairs);
                }
            } else {
                st.parsed = next;
            }
        }

        function syncAndCommitEntries(state, nextEntries) {
            assertParamsBudget(nextEntries);
            if (state.owner !== null) {
                const owner = getUrlState(state.owner);
                const serialized = serializeEntries(nextEntries);
                owner.parsed = urlUpdate(owner.parsed.href, "search", serialized ? `?${serialized}` : "");
                state.canonical = isCanonicalSearch(owner.parsed.search, nextEntries);
            }
            state.entries = nextEntries;
            state.bytes = paramsEntriesBytes(nextEntries);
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
                const state = { __proto__: null, entries: [], owner: null, canonical: true, bytes: 0 };
                weakMapSet(searchParamsState, this, state);
                if (init === undefined || init === "") {
                    return;
                }
                if (typeof init === "string") {
                    state.entries = parseQueryPairs(toUsvString(init));
                    finishParamsState(state);
                    return;
                }
                const otherEntries = getSearchParamsEntries(init);
                if (otherEntries !== null) {
                    for (let i = 0; i < otherEntries.length; i += 1) {
                        const pair = otherEntries[i];
                        pushEntry(state.entries, pair[0], pair[1], state);
                    }
                    finishParamsState(state);
                    return;
                }
                if (arrayIsArray(init) && !hasOwn(init, symbolIterator)) {
                    for (let i = 0; i < init.length; i += 1) {
                        pushPair(state.entries, readPairTuple(init[i]), state);
                    }
                    finishParamsState(state);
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
                            pushPair(state.entries, readPairTuple(step.value), state);
                        }
                    } else {
                        const keys = objectKeys(init);
                        for (let i = 0; i < keys.length; i += 1) {
                            const key = keys[i];
                            pushEntry(state.entries, toUsvString(key), toUsvString(init[key]), state);
                        }
                    }
                    finishParamsState(state);
                    return;
                }
                state.entries = parseQueryPairs(toUsvString(init));
                finishParamsState(state);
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
                if (state.entries.length >= MAX_PARAMS_ENTRIES) throw paramsRangeError();
                if ((state.bytes || 0) + entryBytes(key, val) > MAX_PARAMS_BYTES) {
                    throw paramsRangeError();
                }
                if (state.owner !== null) {
                    const owner = getUrlState(state.owner);
                    if (state.canonical) {
                        const pairStr = `${encodeFormComponent(key)}=${encodeFormComponent(val)}`;
                        // Reuse the owner's already-serialized search instead of
                        // re-serializing every entry on each append (NURL-07).
                        // Valid only while the search is canonical: a
                        // preserved non-canonical spelling (`%20`, `~`)
                        // must be re-serialized below so `url.search`
                        // matches `url.searchParams.toString()`.
                        const curSearch = owner.parsed.search;
                        const base = curSearch && curSearch !== "?" ? curSearch : "";
                        const serialized = base ? `${base}&${pairStr}` : `?${pairStr}`;
                        owner.parsed = urlUpdate(owner.parsed.href, "search", serialized);
                    } else {
                        const nextEntries = [];
                        const nextBudget = { bytes: 0 };
                        for (let i = 0; i < state.entries.length; i += 1) {
                            const pair = state.entries[i];
                            pushEntry(nextEntries, pair[0], pair[1], nextBudget);
                        }
                        pushEntry(nextEntries, key, val, nextBudget);
                        const serialized = serializeEntries(nextEntries);
                        owner.parsed = urlUpdate(
                            owner.parsed.href,
                            "search",
                            serialized ? `?${serialized}` : ""
                        );
                        state.canonical = isCanonicalSearch(owner.parsed.search, nextEntries);
                    }
                }
                pushEntry(state.entries, key, val, state);
            }

            delete(name, value) {
                const state = getSearchParamsState(this);
                if (!state) throw new makeTypeError("Illegal invocation");
                if (arguments.length < 1) {
                    throw new makeTypeError("URLSearchParams.delete requires at least 1 argument");
                }
                const key = toUsvString(name);
                const next = [];
                const nextBudget = { bytes: 0 };
                if (value === undefined) {
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (pair[0] !== key) pushPair(next, pair, nextBudget);
                    }
                } else {
                    const val = toUsvString(value);
                    for (let i = 0; i < state.entries.length; i += 1) {
                        const pair = state.entries[i];
                        if (!(pair[0] === key && pair[1] === val)) pushPair(next, pair, nextBudget);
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
                const nextBudget = { bytes: 0 };
                for (let i = 0; i < state.entries.length; i += 1) {
                    const pair = state.entries[i];
                    if (pair[0] === key) {
                        if (!replaced) {
                            pushEntry(next, key, val, nextBudget);
                            replaced = true;
                        }
                    } else {
                        pushPair(next, pair, nextBudget);
                    }
                }
                if (!replaced) pushEntry(next, key, val, nextBudget);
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

        const symbolToStringTag = Symbol.toStringTag;
        const objectUrlRegistry = objectCreate(null);
        const objectUrlSizes = objectCreate(null);
        let objectUrlCount = 0;
        let objectUrlRetainedBytes = 0;
        // Private Blob brand predicate + trusted ID generator + size
        // probe, bound by the `node:buffer` owner at bootstrap. The
        // mutable globals `Blob` / `crypto.randomUUID` are never read:
        // guest tampering with either cannot forge or skew the registry.
        let boundIsBlob = null;
        let boundMakeId = null;
        let boundBlobSize = null;

        function bindObjectUrlHooks(hooks) {
            if (hooks === null || typeof hooks !== "object") return;
            if (typeof hooks.isBlob === "function") boundIsBlob = hooks.isBlob;
            if (typeof hooks.makeId === "function") boundMakeId = hooks.makeId;
            if (typeof hooks.blobSize === "function") boundBlobSize = hooks.blobSize;
        }

        function resolveObjectURL(url) {
            if (typeof url !== "string") return undefined;
            const text = toUsvString(url);
            return hasOwn(objectUrlRegistry, text) ? objectUrlRegistry[text] : undefined;
        }

        function objectUrlReceived(val) {
            if (val === undefined) return " Received undefined";
            if (val === null) return " Received null";
            if (typeof val === "string") return ` Received type string ('${val}')`;
            if (typeof val === "object") {
                const ctorName = val.constructor && val.constructor.name;
                return ctorName ? ` Received an instance of ${ctorName}` : " Received an instance of Object";
            }
            return ` Received type ${typeof val} (${stringCoerce(val)})`;
        }

        function createObjectURL(obj) {
            if (boundIsBlob === null || boundMakeId === null || !boundIsBlob(obj)) {
                throw encodingError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "obj" argument must be an instance of Blob.${objectUrlReceived(obj)}`,
                );
            }
            if (objectUrlCount >= MAX_OBJECT_URLS) {
                throw encodingError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "too many object URLs",
                );
            }
            const size = boundBlobSize !== null ? boundBlobSize(obj) : 0;
            if (objectUrlRetainedBytes + size > MAX_OBJECT_URL_BYTES) {
                throw encodingError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "too many object URLs",
                );
            }
            // Reserve the slot before generating the ID so no reentrant
            // creation path can bypass the entry cap, and regenerate on
            // collision so duplicate IDs can never skew the registry.
            objectUrlCount += 1;
            try {
                let url = "";
                for (let attempt = 0; attempt < 16; attempt += 1) {
                    url = `blob:nodedata:${boundMakeId()}`;
                    if (!hasOwn(objectUrlRegistry, url)) break;
                    url = "";
                }
                if (url === "") {
                    throw encodingError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        "too many object URLs",
                    );
                }
                defineDataProp(objectUrlRegistry, url, obj);
                defineDataProp(objectUrlSizes, url, size);
                objectUrlRetainedBytes += size;
                return url;
            } catch (err) {
                objectUrlCount -= 1;
                throw err;
            }
        }

        function revokeObjectURL(url) {
            const text = toUsvString(url);
            if (hasOwn(objectUrlRegistry, text)) {
                objectUrlRetainedBytes -= objectUrlSizes[text] || 0;
                delete objectUrlRegistry[text];
                delete objectUrlSizes[text];
                objectUrlCount -= 1;
            }
        }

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
                if (pState) {
                    pState.owner = this;
                    pState.canonical = isCanonicalSearch(parsed.search, pState.entries);
                }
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

            static createObjectURL(obj) { return createObjectURL(obj); }

            static revokeObjectURL(url) {
                if (arguments.length < 1) {
                    throw new makeTypeError('The "url" argument must be specified');
                }
                revokeObjectURL(url);
            }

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

        objectDefineProperty(URL.prototype, symbolToStringTag, {
            __proto__: null,
            value: "URL",
            writable: false,
            enumerable: false,
            configurable: true,
        });
        objectDefineProperty(URLSearchParams.prototype, symbolToStringTag, {
            __proto__: null,
            value: "URLSearchParams",
            writable: false,
            enumerable: false,
            configurable: true,
        });

        return { URL, URLSearchParams, getSearchParamsEntries, resolveObjectURL, bindObjectUrlHooks };
    }
