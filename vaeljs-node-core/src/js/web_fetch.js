    // -------------------------------------------------------------------------
    // Web Fetch API: Headers, File, FormData, Request, Response, fetch
    // -------------------------------------------------------------------------
    const webFetchExports = (() => {
    const MAX_FETCH_BODY_BYTES = 64 * 1024 * 1024;
    const MAX_DATA_URL_BYTES = 16 * 1024 * 1024;
    const MAX_URL_LENGTH = 64 * 1024;
    const MAX_HEADER_ENTRIES = 256;
    const MAX_HEADER_TOTAL_BYTES = 64 * 1024;
    const MAX_UPLOAD_CHUNKS = 16384;
    const MAX_MULTIPART_PARTS = 1000;
    const MAX_PART_HEADER_BYTES = 16 * 1024;
    const MAX_MULTIPART_DECODED_BYTES = 64 * 1024 * 1024;
    const HOST_CODEC_MAX_BYTES = 16 * 1024 * 1024;

    const hostWebFetchAvailable = !!(host.webFetchAvailable);
    const hostWebFetchStart = host.webFetchStart;
    const hostWebFetchRead = host.webFetchRead;
    const hostWebFetchCancel = host.webFetchCancel;
    const hostBufferDecode = host.bufferDecode;
    const hostBufferEncode = host.bufferEncode;
    const hostCryptoRandomBytes = host.cryptoRandomBytes;

    const streamGetReader = fnCallBind(ReadableStream.prototype.getReader);
    const readerRead = fnCallBind(ReadableStreamDefaultReader.prototype.read);
    const readerCancel = fnCallBind(ReadableStreamDefaultReader.prototype.cancel);
    const {
        markReadableStreamDisturbed,
        isReadableStreamDisturbed,
        isReadableStreamLocked: isReadableStreamLockedInternal,
        isReadableStreamOpen: isReadableStreamOpenInternal,
    } = streamWebInternals;

    const makePromise = Promise;
    const promiseResolve = Promise.resolve.bind(Promise);
    const promiseReject = Promise.reject.bind(Promise);
    const promiseThen = fnCallBind(Promise.prototype.then);
    const promiseCatch = fnCallBind(Promise.prototype.catch);

    const makeMap = Map;
    const makeSet = Set;
    const makeWeakMap = WeakMap;
    const makeInt32Array = Int32Array;
    const reflectApply = Reflect.apply;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const objectFreeze = Object.freeze;
    const dateNow = Date.now;
    const numberParseInt = Number.parseInt;

    const mapGet = fnCallBind(Map.prototype.get);
    const mapSet = fnCallBind(Map.prototype.set);
    const mapHas = fnCallBind(Map.prototype.has);
    const mapDelete = fnCallBind(Map.prototype.delete);
    const mapKeys = fnCallBind(Map.prototype.keys);
    const mapForEach = fnCallBind(Map.prototype.forEach);

    const setHas = fnCallBind(Set.prototype.has);

    const weakMapGet = fnCallBind(WeakMap.prototype.get);
    const weakMapSet = fnCallBind(WeakMap.prototype.set);
    const weakMapHas = fnCallBind(WeakMap.prototype.has);
    const weakMapDelete = fnCallBind(WeakMap.prototype.delete);

    const kPrivateBytes = new makeWeakMap();

    // Opaque tokens protect private backing-store views from species/thenable mutation prior to adoption;
    // same-realm confidentiality of public returned objects is out of scope for ECMAScript promises (isolate via separate Runtime / Worker realms).
    function makeByteBox(bytes) {
        const tok = objectCreate(null);
        weakMapSet(kPrivateBytes, tok, bytes);
        return tok;
    }

    function takeByteBox(tok) {
        const bytes = weakMapGet(kPrivateBytes, tok);
        weakMapDelete(kPrivateBytes, tok);
        if (bytes === undefined) {
            throw new makeTypeError("Invalid internal byte token");
        }
        return bytes;
    }

    const arrayJoin = fnCallBind(Array.prototype.join);
    const arraySort = fnCallBind(Array.prototype.sort);

    const stringSlice = fnCallBind(String.prototype.slice);
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringStartsWith = fnCallBind(String.prototype.startsWith);
    const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
    const stringToUpperCase = fnCallBind(String.prototype.toUpperCase);
    const stringCharCodeAt = fnCallBind(String.prototype.charCodeAt);
    const stringRepeat = fnCallBind(String.prototype.repeat);
    const stringReplace = fnCallBind(String.prototype.replace);
    const regExpExec = fnCallBind(RegExp.prototype.exec);
    const regExpTest = fnCallBind(RegExp.prototype.test);

    function defineDataElem(arr, idx, value) {
        objectDefineProperty(arr, idx, {
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    const UTF8_MODE_RAW = 0;
    const UTF8_MODE_ESCAPE_PARAM = 1;
    const UTF8_MODE_STRIP_CTL = 2;
    const UTF8_SCAN_CHUNK_UNITS = 16 * 1024;
    const UTF8_NON_ASCII = /[^\x00-\x7f]/;
    const UTF8_NON_PLAIN_PARAM = /[\x00\r\n"\u0080-\uffff]/;
    const UTF8_NON_ESCAPED_PARAM = /[^\x00\r\n"]/;

    function measureUtf8WithMode(str, limit, mode) {
        let bytes = 0;
        const len = str.length;
        // Even a surrogate pair takes four bytes for two code units. Only
        // strip mode can emit fewer bytes than the number of input units.
        if (len !== 0 && mode !== UTF8_MODE_STRIP_CTL && limit !== undefined && len > limit) {
            throw new makeRangeError(`Body exceeded maximum byte limit of ${limit}`);
        }
        const escape = mode === UTF8_MODE_ESCAPE_PARAM;
        let escapedRun = "";
        if (escape && len >= UTF8_SCAN_CHUNK_UNITS) {
            const first = stringSlice(str, 0, 1);
            if (regExpExec(UTF8_NON_ESCAPED_PARAM, first) === null) {
                escapedRun = stringRepeat(first, UTF8_SCAN_CHUNK_UNITS);
            }
        }
        for (let i = 0; i < len;) {
            let scanEnd = len;
            if (mode !== UTF8_MODE_STRIP_CTL && len - i >= 256) {
                if (i + UTF8_SCAN_CHUNK_UNITS < len) scanEnd = i + UTF8_SCAN_CHUNK_UNITS;
                let width = 0;
                // Repeated escapes are common in oversized parameters. Compare
                // the whole run in the engine without allocating another slice.
                if (escapedRun !== "" && stringStartsWith(str, escapedRun, i)) {
                    width = 3;
                } else {
                    const chunk = stringSlice(str, i, scanEnd);
                    // Single-code-unit searches have no backtracking or lastIndex
                    // state. Call exec directly: even a captured .test would
                    // look up .exec dynamically.
                    if (regExpExec(escape ? UTF8_NON_PLAIN_PARAM : UTF8_NON_ASCII, chunk) === null) {
                        width = 1;
                    } else if (escape && regExpExec(UTF8_NON_ESCAPED_PARAM, chunk) === null) {
                        width = 3;
                    }
                }
                if (width !== 0) {
                    bytes += (scanEnd - i) * width;
                    if (limit !== undefined && bytes > limit) {
                        throw new makeRangeError(`Body exceeded maximum byte limit of ${limit}`);
                    }
                    i = scanEnd;
                    continue;
                }
            }
            // Look ahead in str, not the slice, so a surrogate pair can cross
            // a scan boundary. The next iteration starts after both units.
            for (; i < scanEnd; i++) {
                const c = stringCharCodeAt(str, i);
                if (escape && (c === 0x00 || c === 0x0d || c === 0x0a || c === 0x22)) {
                    bytes += 3;
                } else if (mode === UTF8_MODE_STRIP_CTL && (c === 0x00 || c === 0x0d || c === 0x0a)) {
                    continue;
                } else if (c < 0x80) {
                    bytes += 1;
                } else if (c < 0x800) {
                    bytes += 2;
                } else if (c >= 0xd800 && c <= 0xdbff) {
                    if (i + 1 < len) {
                        const next = stringCharCodeAt(str, i + 1);
                        if (next >= 0xdc00 && next <= 0xdfff) {
                            i += 1;
                            bytes += 4;
                        } else {
                            bytes += 3;
                        }
                    } else {
                        bytes += 3;
                    }
                } else {
                    bytes += 3;
                }
                if (limit !== undefined && bytes > limit) {
                    throw new makeRangeError(`Body exceeded maximum byte limit of ${limit}`);
                }
            }
        }
        return bytes;
    }

    function writeUtf8WithMode(str, dst, offset, mode) {
        let pos = offset;
        const len = str.length;
        for (let i = 0; i < len; i++) {
            const c = stringCharCodeAt(str, i);
            if (mode === UTF8_MODE_ESCAPE_PARAM) {
                if (c === 0x00 || c === 0x0d || c === 0x0a || c === 0x22) {
                    dst[pos++] = 0x25;
                    if (c === 0x00) {
                        dst[pos++] = 0x30;
                        dst[pos++] = 0x30;
                    } else if (c === 0x0d) {
                        dst[pos++] = 0x30;
                        dst[pos++] = 0x44;
                    } else if (c === 0x0a) {
                        dst[pos++] = 0x30;
                        dst[pos++] = 0x41;
                    } else {
                        dst[pos++] = 0x32;
                        dst[pos++] = 0x32;
                    }
                    continue;
                }
            } else if (mode === UTF8_MODE_STRIP_CTL && (c === 0x00 || c === 0x0d || c === 0x0a)) {
                continue;
            }
            if (c < 0x80) {
                dst[pos++] = c;
            } else if (c < 0x800) {
                dst[pos++] = 0xc0 | (c >> 6);
                dst[pos++] = 0x80 | (c & 0x3f);
            } else if (c >= 0xd800 && c <= 0xdbff) {
                if (i + 1 < len) {
                    const next = stringCharCodeAt(str, i + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        i += 1;
                        const cp = 0x10000 + (((c - 0xd800) << 10) | (next - 0xdc00));
                        dst[pos++] = 0xf0 | (cp >> 18);
                        dst[pos++] = 0x80 | ((cp >> 12) & 0x3f);
                        dst[pos++] = 0x80 | ((cp >> 6) & 0x3f);
                        dst[pos++] = 0x80 | (cp & 0x3f);
                        continue;
                    }
                }
                dst[pos++] = 0xef;
                dst[pos++] = 0xbf;
                dst[pos++] = 0xbd;
            } else if (c >= 0xdc00 && c <= 0xdfff) {
                dst[pos++] = 0xef;
                dst[pos++] = 0xbf;
                dst[pos++] = 0xbd;
            } else {
                dst[pos++] = 0xe0 | (c >> 12);
                dst[pos++] = 0x80 | ((c >> 6) & 0x3f);
                dst[pos++] = 0x80 | (c & 0x3f);
            }
        }
        return pos;
    }

    function utf8ByteLength(str, limit) {
        return measureUtf8WithMode(str, limit, UTF8_MODE_RAW);
    }

    function utf8WriteInto(str, dst, offset) {
        return writeUtf8WithMode(str, dst, offset, UTF8_MODE_RAW);
    }

    function utf8ToBytesBounded(str, limit) {
        const byteLen = utf8ByteLength(str, limit);
        const out = new makeUint8Array(byteLen);
        utf8WriteInto(str, out, 0);
        return out;
    }

    function utf8DecodeBounded(bytes) {
        const len = taByteLengthOf(bytes);
        if (len === 0) return "";
        if (len <= HOST_CODEC_MAX_BYTES) {
            return hostBufferEncode(bytes, "utf8");
        }
        const bytesBuf = taBufferOf(bytes);
        const bytesOff = taByteOffsetOf(bytes);
        let out = "";
        let start = 0;
        while (start < len) {
            let end = start + HOST_CODEC_MAX_BYTES;
            if (end >= len) {
                end = len;
            } else {
                // Back up to avoid splitting a multi-byte UTF-8 sequence across chunks.
                let backtrack = 0;
                while (backtrack < 3 && end > start && (bytes[end] & 0xc0) === 0x80) {
                    end -= 1;
                    backtrack += 1;
                }
                if (end === start) {
                    end = start + HOST_CODEC_MAX_BYTES;
                }
            }
            out += hostBufferEncode(new makeUint8Array(bytesBuf, bytesOff + start, end - start), "utf8");
            start = end;
        }
        return out;
    }

    const HEADER_NAME_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
    const HEADER_VALUE_RE = /^[\t \x21-\x7e\x80-\xff]*$/;
    const HTTP_WHITESPACE_TRIM_RE = /^[\t ]+|[\t ]+$/g;
    const HTTP_TOKEN_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
    const HTTP_QUOTED_STRING_TOKEN_RE = /^[\t \x21-\x7e\x80-\xff]*$/;
    const REASON_PHRASE_RE = /^[\t \x21-\x7e\x80-\xff]*$/;
    const MULTIPART_BOUNDARY_RE = /^[0-9A-Za-z'()+_,\-./:=? ]{1,70}$/;
    const NULL_BODY_STATUSES = new makeSet([204, 205, 304]);
    const REDIRECT_STATUSES = new makeSet([301, 302, 303, 307, 308]);
    const FORBIDDEN_METHODS = new makeSet(["CONNECT", "TRACE", "TRACK"]);
    const NORMALIZED_UPPER_METHODS = new makeSet(["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT", "PATCH"]);
    const FORBIDDEN_OUTBOUND_FRAMING_HEADERS = new makeSet(["content-length", "transfer-encoding"]);

    function isHttpWhitespaceChar(ch) {
        return ch === "\t" || ch === "\n" || ch === "\r" || ch === " ";
    }

    function trimHttpWhitespace(str) {
        let start = 0;
        let end = str.length;
        while (start < end && isHttpWhitespaceChar(str[start])) start += 1;
        while (end > start && isHttpWhitespaceChar(str[end - 1])) end -= 1;
        return stringSlice(str, start, end);
    }

    function trimTrailingHttpWhitespace(str) {
        let end = str.length;
        while (end > 0 && isHttpWhitespaceChar(str[end - 1])) end -= 1;
        return stringSlice(str, 0, end);
    }

    function parseMimeType(rawInput) {
        if (typeof rawInput !== "string") return null;
        const input = trimHttpWhitespace(rawInput);
        if (!input) return null;
        const slash = stringIndexOf(input, "/");
        if (slash <= 0) return null;
        const type = stringSlice(input, 0, slash);
        if (!regExpTest(HTTP_TOKEN_RE, type)) return null;
        const len = input.length;
        let pos = slash + 1;
        while (pos < len && input[pos] !== ";") pos += 1;
        const subtype = trimTrailingHttpWhitespace(stringSlice(input, slash + 1, pos));
        if (!subtype || !regExpTest(HTTP_TOKEN_RE, subtype)) return null;
        const lowerType = stringToLowerCase(type);
        const lowerSubtype = stringToLowerCase(subtype);
        const params = new makeMap();
        while (pos < len) {
            pos += 1;
            while (pos < len && isHttpWhitespaceChar(input[pos])) pos += 1;
            if (pos >= len) break;
            const nameStart = pos;
            while (pos < len && input[pos] !== ";" && input[pos] !== "=") pos += 1;
            const paramName = stringToLowerCase(stringSlice(input, nameStart, pos));
            if (pos >= len) break;
            if (input[pos] === ";") continue;
            pos += 1;
            let paramValue = "";
            let wasQuoted = false;
            if (pos < len && input[pos] === "\"") {
                wasQuoted = true;
                pos += 1;
                while (pos < len) {
                    const ch = input[pos];
                    if (ch === "\\") {
                        pos += 1;
                        if (pos < len) {
                            paramValue += input[pos];
                            pos += 1;
                        } else {
                            paramValue += "\\";
                        }
                    } else if (ch === "\"") {
                        pos += 1;
                        break;
                    } else {
                        paramValue += ch;
                        pos += 1;
                    }
                }
                while (pos < len && input[pos] !== ";") pos += 1;
            } else {
                const valStart = pos;
                while (pos < len && input[pos] !== ";") pos += 1;
                paramValue = trimTrailingHttpWhitespace(stringSlice(input, valStart, pos));
                if (paramValue === "") continue;
            }
            if (
                regExpTest(HTTP_TOKEN_RE, paramName) &&
                (wasQuoted || paramValue.length > 0) &&
                regExpTest(HTTP_QUOTED_STRING_TOKEN_RE, paramValue) &&
                !mapHas(params, paramName)
            ) {
                mapSet(params, paramName, paramValue);
            }
        }
        return {
            type: lowerType,
            subtype: lowerSubtype,
            essence: `${lowerType}/${lowerSubtype}`,
            params,
        };
    }

    function serializeMimeType(parsed) {
        if (!parsed) return "";
        let serialized = parsed.essence;
        mapForEach(parsed.params, (val, name) => {
            const needsQuote = val.length === 0 || !regExpTest(HTTP_TOKEN_RE, val);
            if (needsQuote) {
                const escaped = stringReplace(stringReplace(val, /\\/g, "\\\\"), /"/g, "\\\"");
                serialized += `;${name}="${escaped}"`;
            } else {
                serialized += `;${name}=${val}`;
            }
        });
        return serialized;
    }

    let webAbortSignalCtor = null;
    let webAbortControllerCtor = null;
    let getSignalAborted = null;
    let getSignalReason = null;
    let addAbortAlgo = null;
    let removeAbortAlgo = null;

    function bindWebAbort(AbortSignalCtor, AbortControllerCtor, addAlgoFn, removeAlgoFn) {
        if (webAbortSignalCtor !== null) return;
        webAbortSignalCtor = AbortSignalCtor;
        webAbortControllerCtor = AbortControllerCtor;
        const sigProto = AbortSignalCtor.prototype;
        const abortedDesc = getOwnPropertyDescriptor(sigProto, "aborted");
        const reasonDesc = getOwnPropertyDescriptor(sigProto, "reason");
        getSignalAborted = abortedDesc && abortedDesc.get ? fnCallBind(abortedDesc.get) : (s) => Boolean(s.aborted);
        getSignalReason = reasonDesc && reasonDesc.get ? fnCallBind(reasonDesc.get) : (s) => s.reason;
        addAbortAlgo = typeof addAlgoFn === "function" ? addAlgoFn : null;
        removeAbortAlgo = typeof removeAlgoFn === "function" ? removeAlgoFn : null;
    }

    function subscribeInternalAbort(signal, onAbort) {
        if (!signal || !addAbortAlgo) return () => {};
        addAbortAlgo(signal, onAbort);
        return () => {
            if (removeAbortAlgo) {
                removeAbortAlgo(signal, onAbort);
            }
        };
    }

    function isAbortSignalInstance(value) {
        return webAbortSignalCtor !== null && value instanceof webAbortSignalCtor;
    }

    function subscribeSocketAbort(signal, onAbort) {
        if (getSignalAborted !== null && getSignalAborted(signal)) {
            scheduleMicrotask(onAbort);
            return null;
        }
        // The Web installer returns false for unbranded values. Its aborted
        // getter alone cannot distinguish those from non-aborted signals.
        if (addAbortAlgo === null || !addAbortAlgo(signal, onAbort)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal must be an AbortSignal");
        }
        return () => removeAbortAlgo(signal, onAbort);
    }

    function createDefaultAbortSignal() {
        if (webAbortControllerCtor === null) {
            return undefined;
        }
        return new webAbortControllerCtor().signal;
    }

    // -------------------------------------------------------------------------
    // Headers
    // -------------------------------------------------------------------------
    const kHeadersState = new makeWeakMap();
    const kHeadersBrand = Symbol("headersBrand");

    function requireHeadersState(self) {
        const state = weakMapGet(kHeadersState, self);
        if (!state || state.brand !== kHeadersBrand) {
            throw new makeTypeError("Illegal invocation");
        }
        return state;
    }

    function normalizeHeaderName(raw) {
        const name = String(raw);
        if (!regExpTest(HEADER_NAME_RE, name)) {
            throw new makeTypeError(`Invalid header name: ${name}`);
        }
        return stringToLowerCase(name);
    }

    function normalizeHeaderValue(raw) {
        const str = String(raw);
        const trimmed = stringReplace(str, HTTP_WHITESPACE_TRIM_RE, "");
        if (!regExpTest(HEADER_VALUE_RE, trimmed)) {
            throw new makeTypeError("Invalid header value");
        }
        return trimmed;
    }

    function appendHeaderToState(state, rawName, rawValue, checkImmutable) {
        if (checkImmutable && state.immutable) {
            throw new makeTypeError("Headers are immutable");
        }
        const lower = normalizeHeaderName(rawName);
        const value = normalizeHeaderValue(rawValue);
        const addedBytes = lower.length + value.length;
        if (state.entryCount + 1 > MAX_HEADER_ENTRIES) {
            throw new makeRangeError(`Headers exceed maximum entry limit (${MAX_HEADER_ENTRIES})`);
        }
        if (state.totalBytes + addedBytes > MAX_HEADER_TOTAL_BYTES) {
            throw new makeRangeError(`Headers exceed maximum byte limit (${MAX_HEADER_TOTAL_BYTES})`);
        }
        state.entryCount += 1;
        state.totalBytes += addedBytes;
        const existing = mapGet(state.map, lower);
        if (existing) {
            defineDataElem(existing, existing.length, value);
        } else {
            const arr = [];
            defineDataElem(arr, 0, value);
            mapSet(state.map, lower, arr);
        }
    }

    function setHeaderOnState(state, rawName, rawValue, checkImmutable) {
        if (checkImmutable && state.immutable) {
            throw new makeTypeError("Headers are immutable");
        }
        const lower = normalizeHeaderName(rawName);
        const value = normalizeHeaderValue(rawValue);
        const addedBytes = lower.length + value.length;
        const existing = mapGet(state.map, lower);
        let removedCount = 0;
        let removedBytes = 0;
        if (existing) {
            removedCount = existing.length;
            for (let i = 0; i < existing.length; i++) {
                removedBytes += lower.length + existing[i].length;
            }
        }
        const nextCount = state.entryCount - removedCount + 1;
        const nextBytes = state.totalBytes - removedBytes + addedBytes;
        if (nextCount > MAX_HEADER_ENTRIES) {
            throw new makeRangeError(`Headers exceed maximum entry limit (${MAX_HEADER_ENTRIES})`);
        }
        if (nextBytes > MAX_HEADER_TOTAL_BYTES) {
            throw new makeRangeError(`Headers exceed maximum byte limit (${MAX_HEADER_TOTAL_BYTES})`);
        }
        state.entryCount = nextCount;
        state.totalBytes = nextBytes;
        const arr = [];
        defineDataElem(arr, 0, value);
        mapSet(state.map, lower, arr);
    }

    function buildSortedHeaderPairs(state) {
        const keys = [];
        const keyIter = mapKeys(state.map);
        for (const k of keyIter) {
            defineDataElem(keys, keys.length, k);
        }
        arraySort(keys);
        const pairs = [];
        for (let i = 0; i < keys.length; i++) {
            const name = keys[i];
            const values = mapGet(state.map, name);
            if (!values || values.length === 0) continue;
            if (name === "set-cookie") {
                for (let j = 0; j < values.length; j++) {
                    const pair = [];
                    defineDataElem(pair, 0, name);
                    defineDataElem(pair, 1, values[j]);
                    defineDataElem(pairs, pairs.length, pair);
                }
            } else {
                const pair = [];
                defineDataElem(pair, 0, name);
                defineDataElem(pair, 1, arrayJoin(values, ", "));
                defineDataElem(pairs, pairs.length, pair);
            }
        }
        return pairs;
    }

    function cloneHeadersPairs(state, stripFraming = false) {
        const pairs = [];
        mapForEach(state.map, (values, name) => {
            if (stripFraming && setHas(FORBIDDEN_OUTBOUND_FRAMING_HEADERS, name)) {
                return;
            }
            for (let i = 0; i < values.length; i++) {
                const pair = [];
                defineDataElem(pair, 0, name);
                defineDataElem(pair, 1, values[i]);
                defineDataElem(pairs, pairs.length, pair);
            }
        });
        return pairs;
    }

    class Headers {
        constructor(init = undefined) {
            const state = {
                brand: kHeadersBrand,
                map: new makeMap(),
                immutable: false,
                entryCount: 0,
                totalBytes: 0,
            };
            weakMapSet(kHeadersState, this, state);
            if (init === undefined) return;
            if (init === null || typeof init !== "object") {
                throw new makeTypeError("Headers constructor argument must be an object or iterable");
            }
            if (weakMapHas(kHeadersState, init)) {
                const otherState = requireHeadersState(init);
                mapForEach(otherState.map, (values, name) => {
                    for (let i = 0; i < values.length; i++) {
                        appendHeaderToState(state, name, values[i], false);
                    }
                });
                return;
            }
            if (typeof init[Symbol.iterator] === "function") {
                for (const entry of init) {
                    if (entry === null || typeof entry !== "object" || typeof entry[Symbol.iterator] !== "function") {
                        throw new makeTypeError("Header tuple must be iterable");
                    }
                    const iter = entry[Symbol.iterator]();
                    const s0 = iter.next();
                    if (s0.done) {
                        throw new makeTypeError("Header tuple must contain exactly 2 elements");
                    }
                    const s1 = iter.next();
                    if (s1.done) {
                        throw new makeTypeError("Header tuple must contain exactly 2 elements");
                    }
                    const s2 = iter.next();
                    if (!s2.done) {
                        if (typeof iter.return === "function") {
                            try {
                                iter.return();
                            } catch (_ignored) {}
                        }
                        throw new makeTypeError("Header tuple must contain exactly 2 elements");
                    }
                    appendHeaderToState(state, s0.value, s1.value, false);
                }
                return;
            }
            const keys = objectKeys(init);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                appendHeaderToState(state, key, init[key], false);
            }
        }

        append(name, value) {
            if (arguments.length < 2) {
                throw new makeTypeError("Headers.append requires 2 arguments");
            }
            const state = requireHeadersState(this);
            appendHeaderToState(state, name, value, true);
        }

        delete(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("Headers.delete requires 1 argument");
            }
            const state = requireHeadersState(this);
            if (state.immutable) {
                throw new makeTypeError("Headers are immutable");
            }
            const lower = normalizeHeaderName(name);
            const existing = mapGet(state.map, lower);
            if (existing) {
                state.entryCount -= existing.length;
                for (let i = 0; i < existing.length; i++) {
                    state.totalBytes -= lower.length + existing[i].length;
                }
                mapDelete(state.map, lower);
            }
        }

        get(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("Headers.get requires 1 argument");
            }
            const state = requireHeadersState(this);
            const lower = normalizeHeaderName(name);
            const values = mapGet(state.map, lower);
            return values && values.length > 0 ? arrayJoin(values, ", ") : null;
        }

        getSetCookie() {
            const state = requireHeadersState(this);
            const values = mapGet(state.map, "set-cookie");
            if (!values) return [];
            const out = [];
            for (let i = 0; i < values.length; i++) {
                defineDataElem(out, i, values[i]);
            }
            return out;
        }

        has(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("Headers.has requires 1 argument");
            }
            const state = requireHeadersState(this);
            const lower = normalizeHeaderName(name);
            return mapHas(state.map, lower);
        }

        set(name, value) {
            if (arguments.length < 2) {
                throw new makeTypeError("Headers.set requires 2 arguments");
            }
            const state = requireHeadersState(this);
            setHeaderOnState(state, name, value, true);
        }

        forEach(callbackFn, thisArg = undefined) {
            const state = requireHeadersState(this);
            if (typeof callbackFn !== "function") {
                throw new makeTypeError("Headers.forEach callback must be a function");
            }
            const pairs = buildSortedHeaderPairs(state);
            for (let i = 0; i < pairs.length; i++) {
                reflectApply(callbackFn, thisArg, [pairs[i][1], pairs[i][0], this]);
            }
        }

        *entries() {
            const state = requireHeadersState(this);
            const pairs = buildSortedHeaderPairs(state);
            for (let i = 0; i < pairs.length; i++) {
                yield [pairs[i][0], pairs[i][1]];
            }
        }

        *keys() {
            const state = requireHeadersState(this);
            const pairs = buildSortedHeaderPairs(state);
            for (let i = 0; i < pairs.length; i++) {
                yield pairs[i][0];
            }
        }

        *values() {
            const state = requireHeadersState(this);
            const pairs = buildSortedHeaderPairs(state);
            for (let i = 0; i < pairs.length; i++) {
                yield pairs[i][1];
            }
        }

        [Symbol.iterator]() {
            return this.entries();
        }

        get [Symbol.toStringTag]() {
            return "Headers";
        }
    }

    function createImmutableHeaders(pairs) {
        const h = new Headers();
        const state = requireHeadersState(h);
        for (let i = 0; i < pairs.length; i++) {
            appendHeaderToState(state, pairs[i][0], pairs[i][1], false);
        }
        state.immutable = true;
        return h;
    }

    // -------------------------------------------------------------------------
    // FormData
    // -------------------------------------------------------------------------
    const kFormDataState = new makeWeakMap();

    function requireFormDataEntries(self) {
        const state = weakMapGet(kFormDataState, self);
        if (!state) throw new makeTypeError("Illegal invocation");
        return state;
    }

    function normalizeFormDataEntryValue(value, filename, hasFilename) {
        const blobState = getBlobState(value);
        if (blobState !== undefined) {
            const fileMeta = getFileState(value);
            if (fileMeta && !hasFilename) {
                return value;
            }
            const resolvedName = hasFilename ? stringCoerce(filename) : "blob";
            const lastModified = fileMeta ? fileMeta.lastModified : dateNow();
            return createFileFromPrivateBytes(
                copyUint8ArrayExact(blobState.bytes),
                resolvedName,
                blobState.type,
                lastModified,
            );
        }
        if (hasFilename) {
            throw new makeTypeError("FormData filename argument is only valid for Blob values");
        }
        return stringCoerce(value);
    }

    class FormData {
        constructor() {
            weakMapSet(kFormDataState, this, {
                entries: [],
            });
        }

        append(name, value, filename) {
            if (arguments.length < 2) {
                throw new makeTypeError("FormData.append requires at least 2 arguments");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            const normalized = normalizeFormDataEntryValue(value, filename, arguments.length >= 3 && filename !== undefined);
            defineDataElem(state.entries, state.entries.length, { name: key, value: normalized });
        }

        delete(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("FormData.delete requires 1 argument");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            const next = [];
            for (let i = 0; i < state.entries.length; i++) {
                if (state.entries[i].name !== key) {
                    defineDataElem(next, next.length, state.entries[i]);
                }
            }
            state.entries = next;
        }

        get(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("FormData.get requires 1 argument");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            for (let i = 0; i < state.entries.length; i++) {
                if (state.entries[i].name === key) {
                    return state.entries[i].value;
                }
            }
            return null;
        }

        getAll(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("FormData.getAll requires 1 argument");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            const matches = [];
            for (let i = 0; i < state.entries.length; i++) {
                if (state.entries[i].name === key) {
                    defineDataElem(matches, matches.length, state.entries[i].value);
                }
            }
            return matches;
        }

        has(name) {
            if (arguments.length < 1) {
                throw new makeTypeError("FormData.has requires 1 argument");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            for (let i = 0; i < state.entries.length; i++) {
                if (state.entries[i].name === key) return true;
            }
            return false;
        }

        set(name, value, filename) {
            if (arguments.length < 2) {
                throw new makeTypeError("FormData.set requires at least 2 arguments");
            }
            const state = requireFormDataEntries(this);
            const key = String(name);
            const normalized = normalizeFormDataEntryValue(value, filename, arguments.length >= 3 && filename !== undefined);
            const next = [];
            let inserted = false;
            for (let i = 0; i < state.entries.length; i++) {
                const entry = state.entries[i];
                if (entry.name === key) {
                    if (!inserted) {
                        defineDataElem(next, next.length, { name: key, value: normalized });
                        inserted = true;
                    }
                } else {
                    defineDataElem(next, next.length, entry);
                }
            }
            if (!inserted) {
                defineDataElem(next, next.length, { name: key, value: normalized });
            }
            state.entries = next;
        }

        forEach(callbackFn, thisArg = undefined) {
            const state = requireFormDataEntries(this);
            if (typeof callbackFn !== "function") {
                throw new makeTypeError("FormData.forEach callback must be a function");
            }
            for (let i = 0; i < state.entries.length; i++) {
                const entry = state.entries[i];
                reflectApply(callbackFn, thisArg, [entry.value, entry.name, this]);
            }
        }

        *entries() {
            const state = requireFormDataEntries(this);
            for (let i = 0; i < state.entries.length; i++) {
                const pair = [];
                defineDataElem(pair, 0, state.entries[i].name);
                defineDataElem(pair, 1, state.entries[i].value);
                yield pair;
            }
        }

        *keys() {
            const state = requireFormDataEntries(this);
            for (let i = 0; i < state.entries.length; i++) {
                yield state.entries[i].name;
            }
        }

        *values() {
            const state = requireFormDataEntries(this);
            for (let i = 0; i < state.entries.length; i++) {
                yield state.entries[i].value;
            }
        }

        [Symbol.iterator]() {
            return this.entries();
        }

        get [Symbol.toStringTag]() {
            return "FormData";
        }
    }

    function randomBoundary() {
        const bytes = hostCryptoRandomBytes(16);
        return "----vaelFormBoundary" + hostBufferEncode(bytes, "hex");
    }

    const MULTIPART_NAME_PREFIX = "Content-Disposition: form-data; name=\"";
    const MULTIPART_NAME_SUFFIX_TEXT = "\"\r\n\r\n";
    const MULTIPART_FILE_MID = "\"; filename=\"";
    const MULTIPART_FILE_CT_PREFIX = "\"\r\nContent-Type: ";
    const MULTIPART_HEADER_END = "\r\n\r\n";

    const MULTIPART_NAME_PREFIX_BYTES = MULTIPART_NAME_PREFIX.length;
    const MULTIPART_NAME_SUFFIX_TEXT_BYTES = MULTIPART_NAME_SUFFIX_TEXT.length;
    const MULTIPART_FILE_MID_BYTES = MULTIPART_FILE_MID.length;
    const MULTIPART_FILE_CT_PREFIX_BYTES = MULTIPART_FILE_CT_PREFIX.length;
    const MULTIPART_HEADER_END_BYTES = MULTIPART_HEADER_END.length;

    function encodeFormData(formData) {
        const state = requireFormDataEntries(formData);
        const boundary = randomBoundary();
        const leadStr = `--${boundary}\r\n`;
        const leadLen = utf8ByteLength(leadStr, MAX_FETCH_BODY_BYTES);
        const endStr = `--${boundary}--\r\n`;
        const endLen = utf8ByteLength(endStr, MAX_FETCH_BODY_BYTES);

        const partPlans = [];
        let totalLen = endLen;
        if (totalLen > MAX_FETCH_BODY_BYTES) {
            throw new makeRangeError(`FormData body exceeds maximum size (${MAX_FETCH_BODY_BYTES})`);
        }
        for (let i = 0; i < state.entries.length; i++) {
            const entry = state.entries[i];
            const entryBlobState = getBlobState(entry.value);
            if (entryBlobState !== undefined) {
                const fileMeta = getFileState(entry.value);
                const fname = fileMeta ? fileMeta.name : "blob";
                const rawCt = entryBlobState.type ? entryBlobState.type : "application/octet-stream";
                const blobLen = taByteLengthOf(entryBlobState.bytes);
                const fixedHeaderLen = leadLen + MULTIPART_NAME_PREFIX_BYTES + MULTIPART_FILE_MID_BYTES + MULTIPART_FILE_CT_PREFIX_BYTES + MULTIPART_HEADER_END_BYTES;
                if (fixedHeaderLen + blobLen + 2 > MAX_FETCH_BODY_BYTES - totalLen) {
                    throw new makeRangeError(`FormData body exceeds maximum size (${MAX_FETCH_BODY_BYTES})`);
                }
                const headerRem = MAX_FETCH_BODY_BYTES - totalLen - fixedHeaderLen - blobLen - 2;
                const escapedNameLen = measureUtf8WithMode(entry.name, headerRem, UTF8_MODE_ESCAPE_PARAM);
                const escapedFnameLen = measureUtf8WithMode(
                    fname,
                    headerRem - escapedNameLen,
                    UTF8_MODE_ESCAPE_PARAM,
                );
                const safeCtLen = measureUtf8WithMode(
                    rawCt,
                    headerRem - escapedNameLen - escapedFnameLen,
                    UTF8_MODE_STRIP_CTL,
                );
                totalLen += fixedHeaderLen + escapedNameLen + escapedFnameLen + safeCtLen + blobLen + 2;
                defineDataElem(partPlans, i, {
                    name: entry.name,
                    fname,
                    rawCt,
                    bodyBlobBytes: entryBlobState.bytes,
                    bodyText: null,
                });
            } else {
                const fixedHeaderLen = leadLen + MULTIPART_NAME_PREFIX_BYTES + MULTIPART_NAME_SUFFIX_TEXT_BYTES;
                if (fixedHeaderLen + 2 > MAX_FETCH_BODY_BYTES - totalLen) {
                    throw new makeRangeError(`FormData body exceeds maximum size (${MAX_FETCH_BODY_BYTES})`);
                }
                const partRem = MAX_FETCH_BODY_BYTES - totalLen - fixedHeaderLen - 2;
                const escapedNameLen = measureUtf8WithMode(entry.name, partRem, UTF8_MODE_ESCAPE_PARAM);
                const bodyLen = utf8ByteLength(entry.value, partRem - escapedNameLen);
                totalLen += fixedHeaderLen + escapedNameLen + bodyLen + 2;
                defineDataElem(partPlans, i, {
                    name: entry.name,
                    fname: null,
                    rawCt: null,
                    bodyBlobBytes: null,
                    bodyText: entry.value,
                });
            }
        }

        const out = new makeUint8Array(totalLen);
        let offset = 0;
        for (let i = 0; i < partPlans.length; i++) {
            const plan = partPlans[i];
            offset = utf8WriteInto(leadStr, out, offset);
            offset = utf8WriteInto(MULTIPART_NAME_PREFIX, out, offset);
            offset = writeUtf8WithMode(plan.name, out, offset, UTF8_MODE_ESCAPE_PARAM);
            if (plan.bodyBlobBytes !== null) {
                offset = utf8WriteInto(MULTIPART_FILE_MID, out, offset);
                offset = writeUtf8WithMode(plan.fname, out, offset, UTF8_MODE_ESCAPE_PARAM);
                offset = utf8WriteInto(MULTIPART_FILE_CT_PREFIX, out, offset);
                offset = writeUtf8WithMode(plan.rawCt, out, offset, UTF8_MODE_STRIP_CTL);
                offset = utf8WriteInto(MULTIPART_HEADER_END, out, offset);
                typedArraySet(out, plan.bodyBlobBytes, offset);
                offset += taByteLengthOf(plan.bodyBlobBytes);
            } else {
                offset = utf8WriteInto(MULTIPART_NAME_SUFFIX_TEXT, out, offset);
                offset = utf8WriteInto(plan.bodyText, out, offset);
            }
            out[offset++] = 0x0d;
            out[offset++] = 0x0a;
        }
        offset = utf8WriteInto(endStr, out, offset);
        const outLen = taByteLengthOf(out);
        if (offset !== outLen) {
            throw new makeError(`FormData serialization length mismatch (${offset} !== ${outLen})`);
        }
        return {
            bytes: out,
            contentType: `multipart/form-data; boundary=${boundary}`,
        };
    }

    function buildKmpTable(needle) {
        const m = taByteLengthOf(needle);
        const table = new makeInt32Array(m);
        let j = 0;
        for (let i = 1; i < m; i++) {
            while (j > 0 && needle[i] !== needle[j]) {
                j = table[j - 1];
            }
            if (needle[i] === needle[j]) {
                j += 1;
            }
            table[i] = j;
        }
        return table;
    }

    function bytesIndexOfKmp(haystack, needle, table, fromIndex) {
        const n = taByteLengthOf(haystack);
        const m = taByteLengthOf(needle);
        if (m === 0) return fromIndex;
        let j = 0;
        for (let i = fromIndex; i < n; i++) {
            while (j > 0 && haystack[i] !== needle[j]) {
                j = table[j - 1];
            }
            if (haystack[i] === needle[j]) {
                j += 1;
                if (j === m) {
                    return i - m + 1;
                }
            }
        }
        return -1;
    }

    function parseMultipartDisposition(headerVal) {
        const nameMatch = /;\s*name="([^"]*)"/i.exec(headerVal) || /;\s*name=([^;\s]+)/i.exec(headerVal);
        const filenameMatch = /;\s*filename="([^"]*)"/i.exec(headerVal);
        const unescapeParam = (s) => stringReplace(
            stringReplace(
                stringReplace(
                    stringReplace(s, /%22/g, "\""),
                    /%0D/gi,
                    "\r",
                ),
                /%0A/gi,
                "\n",
            ),
            /%00/g,
            "\0",
        );
        return {
            name: nameMatch ? unescapeParam(nameMatch[1]) : null,
            filename: filenameMatch ? unescapeParam(filenameMatch[1]) : undefined,
        };
    }

    function validateMultipartBoundary(rawBoundary) {
        if (!rawBoundary || rawBoundary.length > 70 || !regExpTest(MULTIPART_BOUNDARY_RE, rawBoundary)) {
            return false;
        }
        if (rawBoundary[rawBoundary.length - 1] === " ") {
            return false;
        }
        return true;
    }

    function hexNibbleValue(b) {
        if (b >= 0x30 && b <= 0x39) return b - 0x30;
        if (b >= 0x41 && b <= 0x46) return b - 0x41 + 10;
        if (b >= 0x61 && b <= 0x66) return b - 0x61 + 10;
        return -1;
    }

    function decodeFormUrlencodedSlice(bytes, start, end) {
        const out = new makeUint8Array(end - start);
        let w = 0;
        for (let i = start; i < end; i++) {
            const b = bytes[i];
            if (b === 0x2b) {
                out[w++] = 0x20;
            } else if (b === 0x25 && i + 2 < end) {
                const hi = hexNibbleValue(bytes[i + 1]);
                const lo = hexNibbleValue(bytes[i + 2]);
                if (hi !== -1 && lo !== -1) {
                    out[w++] = (hi << 4) | lo;
                    i += 2;
                    continue;
                }
                out[w++] = b;
            } else {
                out[w++] = b;
            }
        }
        return new makeUint8Array(taBufferOf(out), taByteOffsetOf(out), w);
    }

    function findValidMultipartBoundary(bytes, boundaryDelim, boundaryTable, fromPos, isInitial) {
        const len = taByteLengthOf(bytes);
        const delimLen = taByteLengthOf(boundaryDelim);
        let searchFrom = fromPos;
        while (searchFrom < len) {
            const idx = bytesIndexOfKmp(bytes, boundaryDelim, boundaryTable, searchFrom);
            if (idx === -1) return null;
            let bodyEnd = idx;
            let validLineStart = false;
            if (isInitial) {
                validLineStart = idx === 0 || (idx >= 2 && bytes[idx - 2] === 0x0d && bytes[idx - 1] === 0x0a);
            } else if (idx >= fromPos + 2 && bytes[idx - 2] === 0x0d && bytes[idx - 1] === 0x0a) {
                bodyEnd = idx - 2;
                validLineStart = true;
            }
            if (!validLineStart) {
                searchFrom = idx + 1;
                continue;
            }
            const afterDelim = idx + delimLen;
            if (afterDelim + 1 < len && bytes[afterDelim] === 0x2d && bytes[afterDelim + 1] === 0x2d) {
                let p = afterDelim + 2;
                while (p < len && (bytes[p] === 0x20 || bytes[p] === 0x09)) {
                    p += 1;
                }
                if (p === len || (p + 1 < len && bytes[p] === 0x0d && bytes[p + 1] === 0x0a)) {
                    return {
                        bodyEnd,
                        nextPos: p === len ? len : p + 2,
                        isClose: true,
                    };
                }
                searchFrom = idx + 1;
                continue;
            }
            let p = afterDelim;
            while (p < len && (bytes[p] === 0x20 || bytes[p] === 0x09)) {
                p += 1;
            }
            if (p + 1 < len && bytes[p] === 0x0d && bytes[p + 1] === 0x0a) {
                return {
                    bodyEnd,
                    nextPos: p + 2,
                    isClose: false,
                };
            }
            searchFrom = idx + 1;
        }
        return null;
    }

    function parseFormDataFromBytes(bytes, contentTypeHeader) {
        const parsedMime = parseMimeType(contentTypeHeader);
        if (!parsedMime) {
            throw new makeTypeError("Could not parse content as FormData");
        }
        const fd = new FormData();
        if (parsedMime.essence === "application/x-www-form-urlencoded") {
            const totalBytes = taByteLengthOf(bytes);
            let pos = 0;
            let count = 0;
            let decodedBytes = 0;
            while (pos < totalBytes) {
                let amp = pos;
                while (amp < totalBytes && bytes[amp] !== 0x26) {
                    amp += 1;
                }
                const segStart = pos;
                const segEnd = amp;
                pos = amp + 1;
                if (segStart === segEnd) continue;
                count += 1;
                if (count > MAX_MULTIPART_PARTS) {
                    throw new makeRangeError(`FormData exceeded maximum entry limit (${MAX_MULTIPART_PARTS})`);
                }
                let eq = segStart;
                while (eq < segEnd && bytes[eq] !== 0x3d) {
                    eq += 1;
                }
                const decodedName = decodeFormUrlencodedSlice(bytes, segStart, eq < segEnd ? eq : segEnd);
                const decodedVal = decodeFormUrlencodedSlice(bytes, eq < segEnd ? eq + 1 : segEnd, segEnd);
                decodedBytes += taByteLengthOf(decodedName) + taByteLengthOf(decodedVal);
                if (decodedBytes > MAX_MULTIPART_DECODED_BYTES) {
                    throw new makeRangeError(`FormData decoded payload exceeds limit (${MAX_MULTIPART_DECODED_BYTES})`);
                }
                fd.append(utf8DecodeBounded(decodedName), utf8DecodeBounded(decodedVal));
            }
            return fd;
        }
        if (parsedMime.essence === "multipart/form-data") {
            const boundary = mapGet(parsedMime.params, "boundary");
            if (!boundary) {
                throw new makeTypeError("Missing multipart boundary");
            }
            if (!validateMultipartBoundary(boundary)) {
                throw new makeTypeError("Invalid multipart boundary");
            }
            const boundaryDelim = utf8ToBytesBounded("--" + boundary, 256);
            const headerEndMarker = utf8ToBytesBounded("\r\n\r\n", 16);

            const boundaryTable = buildKmpTable(boundaryDelim);
            const headerEndTable = buildKmpTable(headerEndMarker);

            const first = findValidMultipartBoundary(bytes, boundaryDelim, boundaryTable, 0, true);
            if (first === null) {
                throw new makeTypeError("Invalid multipart/form-data payload");
            }
            if (first.isClose) {
                return fd;
            }
            const bodyBuf = taBufferOf(bytes);
            const bodyOff = taByteOffsetOf(bytes);
            const bodyLen = taByteLengthOf(bytes);
            let pos = first.nextPos;
            let partCount = 0;
            let decodedTotalBytes = 0;
            let sawClosingBoundary = false;
            while (pos < bodyLen) {
                partCount += 1;
                if (partCount > MAX_MULTIPART_PARTS) {
                    throw new makeRangeError(`Multipart payload exceeded maximum part count (${MAX_MULTIPART_PARTS})`);
                }
                const hdrEnd = bytesIndexOfKmp(bytes, headerEndMarker, headerEndTable, pos);
                if (hdrEnd === -1) {
                    throw new makeTypeError("Malformed multipart/form-data part headers");
                }
                if (hdrEnd - pos > MAX_PART_HEADER_BYTES) {
                    throw new makeRangeError(`Multipart part headers exceed maximum size (${MAX_PART_HEADER_BYTES})`);
                }
                // Decode multipart part metadata as UTF-8 so non-ASCII field names and
                // filenames preserve Unicode, while part body bytes stay untouched.
                const hdrText = utf8DecodeBounded(new makeUint8Array(bodyBuf, bodyOff + pos, hdrEnd - pos));
                const bodyStart = hdrEnd + 4;
                const nextBoundary = findValidMultipartBoundary(
                    bytes,
                    boundaryDelim,
                    boundaryTable,
                    bodyStart,
                    false,
                );
                if (nextBoundary === null) {
                    throw new makeTypeError("Unterminated multipart/form-data part");
                }
                const partBytes = new makeUint8Array(
                    bodyBuf,
                    bodyOff + bodyStart,
                    nextBoundary.bodyEnd - bodyStart,
                );
                decodedTotalBytes += taByteLengthOf(partBytes);
                if (decodedTotalBytes > MAX_MULTIPART_DECODED_BYTES) {
                    throw new makeRangeError(`Multipart decoded output exceeds limit (${MAX_MULTIPART_DECODED_BYTES})`);
                }
                let disposition = "";
                let partContentType = "";
                const hdrLines = hdrText.split("\r\n");
                for (let i = 0; i < hdrLines.length; i++) {
                    const line = hdrLines[i];
                    const colon = stringIndexOf(line, ":");
                    if (colon === -1) continue;
                    const hName = stringToLowerCase(stringReplace(stringSlice(line, 0, colon), HTTP_WHITESPACE_TRIM_RE, ""));
                    const hVal = stringReplace(stringSlice(line, colon + 1), HTTP_WHITESPACE_TRIM_RE, "");
                    if (hName === "content-disposition") disposition = hVal;
                    else if (hName === "content-type") partContentType = hVal;
                }
                const parsedDisp = parseMultipartDisposition(disposition);
                if (parsedDisp.name !== null) {
                    decodedTotalBytes += utf8ByteLength(parsedDisp.name, MAX_MULTIPART_DECODED_BYTES);
                    if (decodedTotalBytes > MAX_MULTIPART_DECODED_BYTES) {
                        throw new makeRangeError(`Multipart decoded output exceeds limit (${MAX_MULTIPART_DECODED_BYTES})`);
                    }
                    if (parsedDisp.filename !== undefined) {
                        fd.append(
                            parsedDisp.name,
                            createFileFromPrivateBytes(
                                copyUint8ArrayExact(partBytes),
                                parsedDisp.filename,
                                partContentType || "application/octet-stream",
                            ),
                        );
                    } else {
                        fd.append(parsedDisp.name, utf8DecodeBounded(partBytes));
                    }
                }
                if (nextBoundary.isClose) {
                    sawClosingBoundary = true;
                    break;
                }
                pos = nextBoundary.nextPos;
            }
            if (!sawClosingBoundary) {
                throw new makeTypeError("Missing closing multipart/form-data boundary");
            }
            return fd;
        }
        throw new makeTypeError("Could not parse content as FormData");
    }

    // -------------------------------------------------------------------------
    // Shared Body Machinery (Request & Response)
    // -------------------------------------------------------------------------
    function isFormUnescapedByte(b) {
        return (
            (b >= 0x41 && b <= 0x5a) ||
            (b >= 0x61 && b <= 0x7a) ||
            (b >= 0x30 && b <= 0x39) ||
            b === 0x2d ||
            b === 0x2e ||
            b === 0x5f
        );
    }

    function formUrlencodedStrByteLen(str, limit) {
        let bytes = 0;
        const len = str.length;
        for (let i = 0; i < len; i++) {
            const c = stringCharCodeAt(str, i);
            if (c < 0x80) {
                bytes += (c === 0x20 || isFormUnescapedByte(c)) ? 1 : 3;
            } else if (c < 0x800) {
                bytes += 6;
            } else if (c >= 0xd800 && c <= 0xdbff) {
                if (i + 1 < len) {
                    const next = stringCharCodeAt(str, i + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        i += 1;
                        bytes += 12;
                    } else {
                        bytes += 9;
                    }
                } else {
                    bytes += 9;
                }
            } else {
                bytes += 9;
            }
            if (bytes > limit) {
                throw new makeRangeError(`Body exceeded maximum byte limit of ${MAX_FETCH_BODY_BYTES}`);
            }
        }
        return bytes;
    }

    const HEX_UPPER = "0123456789ABCDEF";

    function writePercentOctet(dst, pos, b) {
        dst[pos++] = 0x25;
        dst[pos++] = stringCharCodeAt(HEX_UPPER, (b >> 4) & 0x0f);
        dst[pos++] = stringCharCodeAt(HEX_UPPER, b & 0x0f);
        return pos;
    }

    function formUrlencodedWriteInto(str, dst, offset) {
        let pos = offset;
        const len = str.length;
        for (let i = 0; i < len; i++) {
            const c = stringCharCodeAt(str, i);
            if (c < 0x80) {
                if (c === 0x20) {
                    dst[pos++] = 0x2b;
                } else if (isFormUnescapedByte(c)) {
                    dst[pos++] = c;
                } else {
                    pos = writePercentOctet(dst, pos, c);
                }
            } else if (c < 0x800) {
                pos = writePercentOctet(dst, pos, 0xc0 | (c >> 6));
                pos = writePercentOctet(dst, pos, 0x80 | (c & 0x3f));
            } else if (c >= 0xd800 && c <= 0xdbff) {
                if (i + 1 < len) {
                    const next = stringCharCodeAt(str, i + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        i += 1;
                        const cp = 0x10000 + (((c - 0xd800) << 10) | (next - 0xdc00));
                        pos = writePercentOctet(dst, pos, 0xf0 | (cp >> 18));
                        pos = writePercentOctet(dst, pos, 0x80 | ((cp >> 12) & 0x3f));
                        pos = writePercentOctet(dst, pos, 0x80 | ((cp >> 6) & 0x3f));
                        pos = writePercentOctet(dst, pos, 0x80 | (cp & 0x3f));
                        continue;
                    }
                }
                pos = writePercentOctet(dst, pos, 0xef);
                pos = writePercentOctet(dst, pos, 0xbf);
                pos = writePercentOctet(dst, pos, 0xbd);
            } else if (c >= 0xdc00 && c <= 0xdfff) {
                pos = writePercentOctet(dst, pos, 0xef);
                pos = writePercentOctet(dst, pos, 0xbf);
                pos = writePercentOctet(dst, pos, 0xbd);
            } else {
                pos = writePercentOctet(dst, pos, 0xe0 | (c >> 12));
                pos = writePercentOctet(dst, pos, 0x80 | ((c >> 6) & 0x3f));
                pos = writePercentOctet(dst, pos, 0x80 | (c & 0x3f));
            }
        }
        return pos;
    }

    function encodeFormSearchParams(entries) {
        let total = 0;
        for (let i = 0; i < entries.length; i++) {
            const sepLen = i > 0 ? 1 : 0;
            if (sepLen + 1 > MAX_FETCH_BODY_BYTES - total) {
                throw new makeRangeError(`Body exceeded maximum byte limit of ${MAX_FETCH_BODY_BYTES}`);
            }
            const pair = entries[i];
            const nameLen = formUrlencodedStrByteLen(pair[0], MAX_FETCH_BODY_BYTES - total - sepLen - 1);
            const valLen = formUrlencodedStrByteLen(pair[1], MAX_FETCH_BODY_BYTES - total - sepLen - 1 - nameLen);
            total += sepLen + nameLen + 1 + valLen;
        }
        const out = new makeUint8Array(total);
        let offset = 0;
        for (let i = 0; i < entries.length; i++) {
            if (i > 0) out[offset++] = 0x26;
            const pair = entries[i];
            offset = formUrlencodedWriteInto(pair[0], out, offset);
            out[offset++] = 0x3d;
            offset = formUrlencodedWriteInto(pair[1], out, offset);
        }
        return out;
    }

    function makeBytesReadableStream(bytes) {
        return new ReadableStream({
            start(controller) {
                if (taByteLengthOf(bytes) > 0) {
                    controller.enqueue(copyUint8ArrayExact(bytes));
                }
                controller.close();
            },
        });
    }

    function makeClosedEmptyStream() {
        return new ReadableStream({
            start(controller) {
                controller.close();
            },
        });
    }

    function makeClosedDisturbedStream() {
        const stream = makeClosedEmptyStream();
        markReadableStreamDisturbed(stream);
        return stream;
    }

    function extractBodyInit(rawBody) {
        if (rawBody === null || rawBody === undefined) {
            return {
                isNull: true,
                bytes: new makeUint8Array(0),
                stream: null,
                contentType: null,
            };
        }
        if (rawBody instanceof ReadableStream) {
            if (isReadableStreamLockedInternal(rawBody) || isReadableStreamDisturbed(rawBody)) {
                throw new makeTypeError("ReadableStream is locked or disturbed");
            }
            return {
                isNull: false,
                bytes: null,
                stream: rawBody,
                contentType: null,
            };
        }
        const rawBlobState = getBlobState(rawBody);
        if (rawBlobState !== undefined) {
            const len = taByteLengthOf(rawBlobState.bytes);
            if (len > MAX_FETCH_BODY_BYTES) {
                throw new makeRangeError(`Body exceeded maximum byte limit of ${MAX_FETCH_BODY_BYTES}`);
            }
            return {
                isNull: false,
                bytes: copyUint8ArrayExact(rawBlobState.bytes),
                stream: null,
                contentType: rawBlobState.type || null,
            };
        }
        const searchEntries = getSearchParamsEntries(rawBody);
        if (searchEntries !== null) {
            return {
                isNull: false,
                bytes: encodeFormSearchParams(searchEntries),
                stream: null,
                contentType: "application/x-www-form-urlencoded;charset=UTF-8",
            };
        }
        if (rawBody instanceof FormData) {
            const encoded = encodeFormData(rawBody);
            return {
                isNull: false,
                bytes: encoded.bytes,
                stream: null,
                contentType: encoded.contentType,
            };
        }
        const view = readViewSlice(rawBody);
        if (view !== null) {
            const len = taByteLengthOf(view);
            if (len > MAX_FETCH_BODY_BYTES) {
                throw new makeRangeError(`Body exceeded maximum byte limit of ${MAX_FETCH_BODY_BYTES}`);
            }
            const copy = new makeUint8Array(len);
            typedArraySet(copy, view);
            return {
                isNull: false,
                bytes: copy,
                stream: null,
                contentType: null,
            };
        }
        if (isRealArrayBuffer(rawBody)) {
            return {
                isNull: false,
                bytes: copyArrayBufferBytes(rawBody, MAX_FETCH_BODY_BYTES),
                stream: null,
                contentType: null,
            };
        }
        return {
            isNull: false,
            bytes: utf8ToBytesBounded(String(rawBody), MAX_FETCH_BODY_BYTES),
            stream: null,
            contentType: "text/plain;charset=UTF-8",
        };
    }

    async function readStreamToBytes(stream, maxBytes, signal = undefined) {
        const reader = stream.getReader();
        let buf = null;
        let capacity = 0;
        let total = 0;
        let chunkCount = 0;
        let rejectAbort = null;
        let abortedErr = null;
        let hasAborted = false;
        let unsubAbort = () => {};
        const abortPromise = signal
            ? new makePromise((_resolve, reject) => {
                  rejectAbort = reject;
              })
            : null;
        if (abortPromise !== null) {
            promiseCatch(abortPromise, () => {});
        }
        const triggerAbort = () => {
            if (hasAborted) return;
            hasAborted = true;
            abortedErr = getSignalReason(signal);
            try {
                promiseCatch(promiseResolve(reader.cancel(abortedErr)), () => {});
            } catch (_ignored) {}
            if (rejectAbort) {
                const rej = rejectAbort;
                rejectAbort = null;
                rej(abortedErr);
            }
        };
        if (signal) {
            if (getSignalAborted(signal)) {
                triggerAbort();
            } else {
                unsubAbort = subscribeInternalAbort(signal, triggerAbort);
            }
        }

        const ensureCapacity = (needed) => {
            if (needed <= capacity) return;
            let nextCap = capacity > 0 ? capacity * 2 : 4096;
            if (nextCap < needed) nextCap = needed;
            if (nextCap > maxBytes) nextCap = maxBytes;
            const nextBuf = new makeUint8Array(nextCap);
            if (buf !== null && total > 0) {
                typedArraySet(nextBuf, new makeUint8Array(taBufferOf(buf), taByteOffsetOf(buf), total), 0);
            }
            buf = nextBuf;
            capacity = nextCap;
        };

        try {
            if (hasAborted) {
                throw abortedErr;
            }
            while (true) {
                const readPromise = reader.read();
                const step = abortPromise !== null
                    ? await makePromise.race([readPromise, abortPromise])
                    : await readPromise;
                if (hasAborted) {
                    throw abortedErr;
                }
                if (step.done) break;
                chunkCount += 1;
                if (chunkCount > MAX_UPLOAD_CHUNKS) {
                    const err = new makeRangeError(`Stream exceeded maximum chunk count of ${MAX_UPLOAD_CHUNKS}`);
                    try {
                        promiseCatch(promiseResolve(reader.cancel(err)), () => {});
                    } catch (_ignored) {}
                    throw err;
                }
                const chunk = step.value;
                if (typeof chunk === "string") {
                    if (chunk.length === 0) continue;
                    const remaining = maxBytes - total;
                    let byteLen;
                    try {
                        byteLen = utf8ByteLength(chunk, remaining);
                    } catch (limitErr) {
                        try {
                            promiseCatch(promiseResolve(reader.cancel(limitErr)), () => {});
                        } catch (_ignored) {}
                        throw limitErr;
                    }
                    if (byteLen === 0) continue;
                    ensureCapacity(total + byteLen);
                    utf8WriteInto(chunk, buf, total);
                    total += byteLen;
                } else {
                    const view = readViewSlice(chunk);
                    if (view !== null) {
                        const byteLen = taByteLengthOf(view);
                        if (byteLen === 0) continue;
                        if (total + byteLen > maxBytes) {
                            const err = new makeRangeError(`Body exceeded maximum byte limit of ${maxBytes}`);
                            try {
                                promiseCatch(promiseResolve(reader.cancel(err)), () => {});
                            } catch (_ignored) {}
                            throw err;
                        }
                        ensureCapacity(total + byteLen);
                        typedArraySet(buf, view, total);
                        total += byteLen;
                    } else if (isRealArrayBuffer(chunk)) {
                        const byteLen = abByteLengthOf(chunk);
                        if (byteLen === 0) continue;
                        if (total + byteLen > maxBytes) {
                            const err = new makeRangeError(`Body exceeded maximum byte limit of ${maxBytes}`);
                            try {
                                promiseCatch(promiseResolve(reader.cancel(err)), () => {});
                            } catch (_ignored) {}
                            throw err;
                        }
                        ensureCapacity(total + byteLen);
                        typedArraySet(buf, new makeUint8Array(chunk), total);
                        total += byteLen;
                    } else {
                        const err = new makeTypeError("ReadableStream body chunks must be ArrayBufferView, ArrayBuffer, or string");
                        try {
                            promiseCatch(promiseResolve(reader.cancel(err)), () => {});
                        } catch (_ignored) {}
                        throw err;
                    }
                }
            }
        } finally {
            unsubAbort();
            try {
                reader.releaseLock();
            } catch (_ignored) {}
        }
        const out = buf === null
            ? new makeUint8Array(0)
            : copyUint8ArrayExact(new makeUint8Array(taBufferOf(buf), taByteOffsetOf(buf), total));
        return makeByteBox(out);
    }

    function isBodyUsed(bodyState) {
        if (bodyState.isNull) return false;
        if (bodyState.used) return true;
        if (bodyState.stream !== null && isReadableStreamDisturbed(bodyState.stream)) return true;
        return false;
    }

    function isBodyUnusable(bodyState) {
        if (bodyState.isNull) return false;
        if (bodyState.used) return true;
        if (
            bodyState.stream !== null &&
            (isReadableStreamDisturbed(bodyState.stream) || isReadableStreamLockedInternal(bodyState.stream))
        ) {
            return true;
        }
        return false;
    }

    function getBodyStream(bodyState) {
        if (bodyState.isNull) return null;
        if (bodyState.stream === null) {
            if (bodyState.used) {
                bodyState.stream = makeClosedDisturbedStream();
            } else {
                bodyState.stream = makeBytesReadableStream(bodyState.bytes);
            }
        }
        return bodyState.stream;
    }

    function consumeBodyBytes(bodyState, signal = undefined) {
        if (bodyState.isNull) {
            return promiseResolve(makeByteBox(new makeUint8Array(0)));
        }
        if (isBodyUnusable(bodyState)) {
            return promiseReject(new makeTypeError("Body has already been used"));
        }
        bodyState.used = true;
        if (bodyState.stream !== null) {
            return readStreamToBytes(bodyState.stream, MAX_FETCH_BODY_BYTES, signal);
        }
        const out = bodyState.bytes;
        bodyState.bytes = new makeUint8Array(0);
        return promiseResolve(makeByteBox(out));
    }

    function transferBodyState(bodyState) {
        if (isBodyUnusable(bodyState)) {
            throw new makeTypeError("Cannot construct Request with a Request whose body has already been used");
        }
        if (bodyState.isNull) {
            return { isNull: true, used: false, bytes: new makeUint8Array(0), stream: null };
        }
        // Obtain/materialize the source stream and permanently lock it with a
        // dedicated reader so any retained reference `held = original.body` cannot
        // steal bytes or bypass bodyUsed ownership, while forwarding cancel(reason)
        // directly without teeing.
        const origStream = getBodyStream(bodyState);
        bodyState.bytes = new makeUint8Array(0);
        bodyState.used = true;
        const reader = streamGetReader(origStream);
        let proxyCancelled = false;
        const proxyStream = new ReadableStream({
            async pull(controller) {
                const step = await readerRead(reader);
                if (proxyCancelled) return;
                if (step && step.done) {
                    controller.close();
                    return;
                }
                controller.enqueue(step ? step.value : undefined);
            },
            cancel(reason) {
                proxyCancelled = true;
                return readerCancel(reader, reason);
            },
        });
        return { isNull: false, used: false, bytes: null, stream: proxyStream };
    }

    function cloneBodyState(bodyState) {
        if (isBodyUnusable(bodyState)) {
            throw new makeTypeError("Cannot clone body that has already been used or locked");
        }
        if (bodyState.isNull) {
            return { isNull: true, used: false, bytes: new makeUint8Array(0), stream: null };
        }
        if (bodyState.stream !== null) {
            const branches = bodyState.stream.tee();
            bodyState.stream = branches[0];
            return { isNull: false, used: false, bytes: null, stream: branches[1] };
        }
        return {
            isNull: false,
            used: false,
            bytes: copyUint8ArrayExact(bodyState.bytes),
            stream: null,
        };
    }

    function extractContentTypeMime(headersObj) {
        const ct = headersObj.get("content-type");
        if (!ct) return "";
        return serializeMimeType(parseMimeType(ct));
    }

    // -------------------------------------------------------------------------
    // Request
    // -------------------------------------------------------------------------
    const kRequestState = new makeWeakMap();
    const kRequestToken = Symbol("requestInternal");

    function requireRequestState(self) {
        const state = weakMapGet(kRequestState, self);
        if (!state) throw new makeTypeError("Illegal invocation");
        return state;
    }

    function normalizeMethodName(raw) {
        const str = String(raw);
        if (!regExpTest(HEADER_NAME_RE, str)) {
            throw new makeTypeError(`Invalid HTTP method: ${str}`);
        }
        const upper = stringToUpperCase(str);
        if (FORBIDDEN_METHODS.has(upper)) {
            throw new makeTypeError(`Forbidden HTTP method: ${str}`);
        }
        if (NORMALIZED_UPPER_METHODS.has(upper)) {
            return upper;
        }
        return str;
    }

    function parseAndValidateRequestUrl(rawInput) {
        const rawStr = String(rawInput);
        if (rawStr.length > MAX_URL_LENGTH) {
            throw new makeRangeError(`URL input exceeds maximum length of ${MAX_URL_LENGTH}`);
        }
        const parsed = new URL(rawStr);
        if (parsed.username !== "" || parsed.password !== "") {
            throw new makeTypeError("Request cannot be constructed from a URL that includes credentials");
        }
        return parsed.href;
    }

    class Request {
        constructor(input, init = undefined) {
            if (init === kRequestToken) {
                return;
            }
            if (arguments.length < 1) {
                throw new makeTypeError("Request constructor requires at least 1 argument");
            }
            let urlStr;
            let method = "GET";
            let headers;
            let redirect = "follow";
            let signal = undefined;
            let bodyState = { isNull: true, used: false, bytes: new makeUint8Array(0), stream: null };

            let inputRequestState = null;
            if (input !== null && typeof input === "object" && weakMapHas(kRequestState, input)) {
                inputRequestState = requireRequestState(input);
                urlStr = inputRequestState.url;
                method = inputRequestState.method;
                headers = new Headers(inputRequestState.headers);
                redirect = inputRequestState.redirect;
                signal = inputRequestState.signal;
            } else {
                urlStr = parseAndValidateRequestUrl(input);
                headers = new Headers();
            }

            if (init !== undefined && init !== null) {
                if (typeof init !== "object") {
                    throw new makeTypeError("RequestInit must be an object");
                }
                const initMethod = ownOpt(init, "method");
                if (initMethod !== undefined) {
                    method = normalizeMethodName(initMethod);
                }
                const initRedirect = ownOpt(init, "redirect");
                if (initRedirect !== undefined) {
                    const r = String(initRedirect);
                    if (r !== "follow" && r !== "manual" && r !== "error") {
                        throw new makeTypeError(`Invalid redirect mode: ${r}`);
                    }
                    redirect = r;
                }
                const initHeaders = ownOpt(init, "headers");
                if (initHeaders !== undefined) {
                    headers = new Headers(initHeaders);
                }
                if (hasOwn(init, "signal")) {
                    const initSig = init.signal;
                    if (initSig === null || initSig === undefined) {
                        signal = createDefaultAbortSignal();
                    } else if (!isAbortSignalInstance(initSig)) {
                        throw new makeTypeError("RequestInit.signal must be an AbortSignal");
                    } else {
                        signal = initSig;
                    }
                }
                const hasInitBody = hasOwn(init, "body") && init.body !== undefined;
                if (hasInitBody) {
                    if (init.body !== null && (method === "GET" || method === "HEAD")) {
                        throw new makeTypeError("Request with GET/HEAD method cannot have body");
                    }
                    const extracted = extractBodyInit(init.body);
                    bodyState = {
                        isNull: extracted.isNull,
                        used: false,
                        bytes: extracted.bytes,
                        stream: extracted.stream,
                    };
                    if (extracted.contentType !== null && !headers.has("content-type")) {
                        headers.set("content-type", extracted.contentType);
                    }
                } else if (inputRequestState !== null && !inputRequestState.body.isNull) {
                    if (method === "GET" || method === "HEAD") {
                        throw new makeTypeError("Request with GET/HEAD method cannot have body");
                    }
                    bodyState = transferBodyState(inputRequestState.body);
                }
            } else if (inputRequestState !== null && !inputRequestState.body.isNull) {
                bodyState = transferBodyState(inputRequestState.body);
            }

            if (signal === undefined) {
                signal = createDefaultAbortSignal();
            }

            weakMapSet(kRequestState, this, {
                url: urlStr,
                method,
                headers,
                redirect,
                signal,
                body: bodyState,
            });
        }

        get url() {
            return requireRequestState(this).url;
        }

        get method() {
            return requireRequestState(this).method;
        }

        get headers() {
            return requireRequestState(this).headers;
        }

        get redirect() {
            return requireRequestState(this).redirect;
        }

        get signal() {
            return requireRequestState(this).signal;
        }

        get body() {
            return getBodyStream(requireRequestState(this).body);
        }

        get bodyUsed() {
            return isBodyUsed(requireRequestState(this).body);
        }

        clone() {
            const state = requireRequestState(this);
            const clonedBody = cloneBodyState(state.body);
            const copy = new Request(undefined, kRequestToken);
            weakMapSet(kRequestState, copy, {
                url: state.url,
                method: state.method,
                headers: new Headers(state.headers),
                redirect: state.redirect,
                signal: state.signal,
                body: clonedBody,
            });
            return copy;
        }

        arrayBuffer() {
            let body;
            try {
                body = requireRequestState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => toArrayBufferCopy(takeByteBox(tok)));
        }

        bytes() {
            let body;
            try {
                body = requireRequestState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => copyUint8ArrayExact(takeByteBox(tok)));
        }

        blob() {
            let state;
            try {
                state = requireRequestState(this);
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(state.body), (tok) =>
                createBlobFromPrivateBytes(takeByteBox(tok), extractContentTypeMime(state.headers))
            );
        }

        formData() {
            let state;
            try {
                state = requireRequestState(this);
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(state.body), (tok) =>
                parseFormDataFromBytes(takeByteBox(tok), state.headers.get("content-type"))
            );
        }

        text() {
            let body;
            try {
                body = requireRequestState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => utf8DecodeBounded(takeByteBox(tok)));
        }

        json() {
            let body;
            try {
                body = requireRequestState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => jsonParse(utf8DecodeBounded(takeByteBox(tok))));
        }

        get [Symbol.toStringTag]() {
            return "Request";
        }
    }

    // -------------------------------------------------------------------------
    // Response
    // -------------------------------------------------------------------------
    const kResponseState = new makeWeakMap();
    const kResponseToken = Symbol("responseInternal");

    function requireResponseState(self) {
        const state = weakMapGet(kResponseState, self);
        if (!state) throw new makeTypeError("Illegal invocation");
        return state;
    }

    // Private bootstrap inspection for `vael:http` (exposed only through
    // the frozen `__vaelHttpBootstrap` carrier, never as a public global):
    // reports a Response body's shape WITHOUT touching the `body` getter,
    // whose materialization clones buffered bytes before `vael:http` can
    // check its size limit or charge its aggregate budget. `read()` for a
    // buffered body transfers the internal bytes (marking the body used,
    // mirroring `consumeBodyBytes`) and returns them WITHOUT copying —
    // the caller copies into its own budgeted buffer.
    function inspectWebResponseBody(res) {
        const state = requireResponseState(res);
        const body = state.body;
        if (body.isNull) {
            return { kind: "null" };
        }
        // A previously-read (consumed/disturbed) or locked body must
        // never be handed to `vael:http` as a fresh empty body: report
        // it distinctly so the HTTP layer rejects the response cleanly
        // instead of silently sending `200` with an empty body.
        if (isBodyUnusable(body)) {
            // Disturbed-but-unlocked special case: the body is
            // unusable as a fresh body ONLY because its stream was
            // disturbed (a reader was taken and released), while the
            // underlying stream is still unlocked and open. Expose
            // that stream (kind stays "unusable" so normal readers
            // still reject) so `vael:http`'s late-`onError` cleanup
            // can cancel it via the pristine cancel and stop the
            // producer — without ever touching `.body`.
            if (!body.used && body.stream !== null
                && isReadableStreamDisturbed(body.stream)
                && !isReadableStreamLockedInternal(body.stream)
                && (typeof isReadableStreamOpenInternal !== "function"
                    || isReadableStreamOpenInternal(body.stream))) {
                return {
                    kind: "unusable",
                    hasUnlockedStream: true,
                    stream: body.stream,
                };
            }
            return { kind: "unusable" };
        }
        if (body.stream !== null) {
            return { kind: "stream", stream: body.stream };
        }
        const bytes = body.bytes;
        if (bytes === null || bytes === undefined) {
            // Transferred bodies always carry a stream; treat a missing
            // buffered store as an (empty) stream via the normal path.
            return { kind: "stream", stream: getBodyStream(body) };
        }
        return {
            kind: "buffered",
            byteLength: taByteLengthOf(bytes),
            read() {
                if (isBodyUnusable(body)) {
                    throw new makeTypeError("Body has already been used");
                }
                body.used = true;
                body.bytes = new makeUint8Array(0);
                return bytes;
            },
        };
    }

    function buildInternalResponse({
        status,
        statusText,
        headers,
        url,
        redirected,
        type,
        bodyBytes,
        bodyStream = null,
    }) {
        const resp = new Response(undefined, kResponseToken);
        const isNull = (bodyBytes === null && bodyStream === null) || NULL_BODY_STATUSES.has(status);
        weakMapSet(kResponseState, resp, {
            status,
            statusText,
            headers,
            url,
            redirected,
            type,
            body: {
                isNull,
                used: false,
                bytes: isNull || bodyStream !== null ? new makeUint8Array(0) : bodyBytes,
                stream: isNull ? null : bodyStream,
            },
        });
        return resp;
    }

    class Response {
        constructor(body = null, init = undefined) {
            if (init === kResponseToken) {
                return;
            }
            if (init !== undefined && init !== null && typeof init !== "object") {
                throw new makeTypeError("ResponseInit must be an object");
            }
            const rawStatus = init !== undefined && init !== null ? ownOpt(init, "status") : undefined;
            const status = rawStatus === undefined ? 200 : Number(rawStatus);
            if (!numberIsInteger(status) || status < 200 || status > 599) {
                throw new makeRangeError(`Invalid Response status code: ${status}`);
            }
            const rawStatusText = init !== undefined && init !== null ? ownOpt(init, "statusText") : undefined;
            const statusText = rawStatusText === undefined ? "" : String(rawStatusText);
            if (!regExpTest(REASON_PHRASE_RE, statusText)) {
                throw new makeTypeError("Invalid Response statusText");
            }
            const rawHeaders = init !== undefined && init !== null ? ownOpt(init, "headers") : undefined;
            const headers = new Headers(rawHeaders);

            if (NULL_BODY_STATUSES.has(status) && body !== null && body !== undefined) {
                throw new makeTypeError(`Response with null body status (${status}) cannot have body`);
            }

            const extracted = extractBodyInit(body);
            if (extracted.contentType !== null && !headers.has("content-type")) {
                headers.set("content-type", extracted.contentType);
            }

            weakMapSet(kResponseState, this, {
                status,
                statusText,
                headers,
                url: "",
                redirected: false,
                type: "default",
                body: {
                    isNull: extracted.isNull,
                    used: false,
                    bytes: extracted.bytes,
                    stream: extracted.stream,
                },
            });
        }

        get type() {
            return requireResponseState(this).type;
        }

        get url() {
            return requireResponseState(this).url;
        }

        get redirected() {
            return requireResponseState(this).redirected;
        }

        get status() {
            return requireResponseState(this).status;
        }

        get ok() {
            const status = requireResponseState(this).status;
            return status >= 200 && status <= 299;
        }

        get statusText() {
            return requireResponseState(this).statusText;
        }

        get headers() {
            return requireResponseState(this).headers;
        }

        get body() {
            return getBodyStream(requireResponseState(this).body);
        }

        get bodyUsed() {
            return isBodyUsed(requireResponseState(this).body);
        }

        clone() {
            const state = requireResponseState(this);
            const clonedBody = cloneBodyState(state.body);
            const copy = new Response(undefined, kResponseToken);
            weakMapSet(kResponseState, copy, {
                status: state.status,
                statusText: state.statusText,
                headers: state.headers && requireHeadersState(state.headers).immutable
                    ? createImmutableHeaders(cloneHeadersPairs(requireHeadersState(state.headers)))
                    : new Headers(state.headers),
                url: state.url,
                redirected: state.redirected,
                type: state.type,
                body: clonedBody,
            });
            return copy;
        }

        arrayBuffer() {
            let body;
            try {
                body = requireResponseState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => toArrayBufferCopy(takeByteBox(tok)));
        }

        bytes() {
            let body;
            try {
                body = requireResponseState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => copyUint8ArrayExact(takeByteBox(tok)));
        }

        blob() {
            let state;
            try {
                state = requireResponseState(this);
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(state.body), (tok) =>
                createBlobFromPrivateBytes(takeByteBox(tok), extractContentTypeMime(state.headers))
            );
        }

        formData() {
            let state;
            try {
                state = requireResponseState(this);
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(state.body), (tok) =>
                parseFormDataFromBytes(takeByteBox(tok), state.headers.get("content-type"))
            );
        }

        text() {
            let body;
            try {
                body = requireResponseState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => utf8DecodeBounded(takeByteBox(tok)));
        }

        json() {
            let body;
            try {
                body = requireResponseState(this).body;
            } catch (err) {
                return promiseReject(err);
            }
            return promiseThen(consumeBodyBytes(body), (tok) => jsonParse(utf8DecodeBounded(takeByteBox(tok))));
        }

        static json(data, init = undefined) {
            const serialized = jsonStringify(data);
            if (serialized === undefined) {
                throw new makeTypeError("Value is not JSON serializable");
            }
            const nextInit = objectCreate(null);
            let rawHeaders;
            if (init !== undefined && init !== null) {
                if (typeof init !== "object") {
                    throw new makeTypeError("ResponseInit must be an object");
                }
                const s = ownOpt(init, "status");
                if (s !== undefined) defineDataProp(nextInit, "status", s);
                const st = ownOpt(init, "statusText");
                if (st !== undefined) defineDataProp(nextInit, "statusText", st);
                rawHeaders = ownOpt(init, "headers");
            }
            const headers = new Headers(rawHeaders);
            if (!headers.has("content-type")) {
                headers.set("content-type", "application/json");
            }
            defineDataProp(nextInit, "headers", headers);
            return new Response(serialized, nextInit);
        }

        static redirect(url, status = 302) {
            const code = Number(status);
            if (!REDIRECT_STATUSES.has(code)) {
                throw new makeRangeError(`Invalid redirect status code: ${status}`);
            }
            const parsed = new URL(String(url));
            return buildInternalResponse({
                status: code,
                statusText: "",
                headers: createImmutableHeaders([["location", parsed.href]]),
                url: "",
                redirected: false,
                type: "default",
                bodyBytes: null,
            });
        }

        static error() {
            return buildInternalResponse({
                status: 0,
                statusText: "",
                headers: createImmutableHeaders([]),
                url: "",
                redirected: false,
                type: "error",
                bodyBytes: null,
            });
        }

        get [Symbol.toStringTag]() {
            return "Response";
        }
    }

    // -------------------------------------------------------------------------
    // data: URL decoder + WHATWG fetch()
    // -------------------------------------------------------------------------
    function parseDataUrl(urlHref) {
        const hashIdx = stringIndexOf(urlHref, "#");
        const noFrag = hashIdx === -1 ? urlHref : stringSlice(urlHref, 0, hashIdx);
        const body = stringSlice(noFrag, 5);
        const comma = stringIndexOf(body, ",");
        if (comma === -1) {
            throw new makeTypeError("Invalid data: URL");
        }
        let meta = stringSlice(body, 0, comma);
        const payload = stringSlice(body, comma + 1);
        if (payload.length > MAX_DATA_URL_BYTES) {
            throw new makeTypeError("data: URL payload exceeds maximum size");
        }
        let isBase64 = false;
        const lowerMeta = stringToLowerCase(meta);
        if (stringSlice(lowerMeta, -7) === ";base64") {
            isBase64 = true;
            meta = stringSlice(meta, 0, meta.length - 7);
        }
        let mimeType = stringReplace(meta, HTTP_WHITESPACE_TRIM_RE, "");
        if (mimeType === "") {
            mimeType = "text/plain;charset=US-ASCII";
        } else if (stringStartsWith(mimeType, ";")) {
            mimeType = "text/plain" + mimeType;
        }
        let decodedBytes;
        if (isBase64) {
            let cleaned;
            try {
                const unescaped = decodeURIComponent(payload);
                cleaned = stringReplace(unescaped, /[\t\n\f\r ]+/g, "");
            } catch (_ignored) {
                cleaned = stringReplace(payload, /[\t\n\f\r ]+/g, "");
            }
            if ((cleaned.length % 4) === 1) {
                throw new makeTypeError("Invalid data: URL base64 payload");
            }
            try {
                decodedBytes = hostBufferDecode(cleaned, "base64");
            } catch (_err) {
                throw new makeTypeError("Invalid data: URL base64 payload");
            }
        } else {
            const out = [];
            for (let i = 0; i < payload.length; i++) {
                const code = stringCharCodeAt(payload, i);
                if (code === 0x25 && i + 2 < payload.length) {
                    const h1 = stringCharCodeAt(payload, i + 1);
                    const h2 = stringCharCodeAt(payload, i + 2);
                    const isHex = (c) =>
                        (c >= 0x30 && c <= 0x39)
                        || (c >= 0x41 && c <= 0x46)
                        || (c >= 0x61 && c <= 0x66);
                    if (isHex(h1) && isHex(h2)) {
                        defineDataElem(out, out.length, numberParseInt(stringSlice(payload, i + 1, i + 3), 16));
                        i += 2;
                        continue;
                    }
                }
                if (code < 0x80) {
                    defineDataElem(out, out.length, code);
                } else {
                    const utf8 = utf8ToBytesBounded(payload[i], MAX_DATA_URL_BYTES);
                    const utf8Len = taByteLengthOf(utf8);
                    for (let j = 0; j < utf8Len; j++) {
                        defineDataElem(out, out.length, utf8[j]);
                    }
                }
                if (out.length > MAX_DATA_URL_BYTES) {
                    throw new makeTypeError("data: URL payload exceeds maximum decoded size");
                }
            }
            decodedBytes = new makeUint8Array(out.length);
            for (let i = 0; i < out.length; i++) {
                decodedBytes[i] = out[i];
            }
        }
        return { mimeType, bytes: decodedBytes };
    }

    let nextWebFetchRequestId = 1;

    function makeFetchBodyStream(bodyId, signal) {
        let closed = false;
        let cancelled = false;
        let pendingAbortReject = null;
        let unsubAbort = () => {};

        const stopAbortSubscription = () => {
            unsubAbort();
            unsubAbort = () => {};
        };

        return new ReadableStream({
            start(controller) {
                if (!signal) return;
                const onAbort = () => {
                    if (closed || cancelled) return;
                    cancelled = true;
                    stopAbortSubscription();
                    try {
                        hostWebFetchCancel(bodyId);
                    } catch (_ignored) {}
                    const reason = getSignalReason(signal);
                    if (pendingAbortReject !== null) {
                        const rej = pendingAbortReject;
                        pendingAbortReject = null;
                        rej(reason);
                    }
                    controller.error(reason);
                };
                if (getSignalAborted(signal)) {
                    onAbort();
                } else {
                    unsubAbort = subscribeInternalAbort(signal, onAbort);
                }
            },
            async pull(controller) {
                if (closed || cancelled) return;
                if (signal && getSignalAborted(signal)) {
                    const reason = getSignalReason(signal);
                    cancelled = true;
                    stopAbortSubscription();
                    try {
                        hostWebFetchCancel(bodyId);
                    } catch (_ignored) {}
                    controller.error(reason);
                    return;
                }
                const readPromise = hostWebFetchRead(bodyId);
                let step;
                try {
                    if (signal) {
                        const abortWait = new makePromise((_resolve, reject) => {
                            pendingAbortReject = reject;
                        });
                        abortWait.catch(() => {});
                        try {
                            step = await makePromise.race([readPromise, abortWait]);
                        } finally {
                            pendingAbortReject = null;
                        }
                    } else {
                        step = await readPromise;
                    }
                } catch (err) {
                    readPromise.catch(() => {});
                    cancelled = true;
                    stopAbortSubscription();
                    try {
                        hostWebFetchCancel(bodyId);
                    } catch (_ignored) {}
                    throw err;
                }
                if (closed || cancelled) return;
                if (step === null || step === undefined) {
                    closed = true;
                    stopAbortSubscription();
                    controller.close();
                    return;
                }
                const rawChunk = ownOpt(step, "chunk");
                const isDone = !!(ownOpt(step, "done"));
                if (rawChunk !== null && rawChunk !== undefined) {
                    const u8 = rawChunk instanceof makeUint8Array ? rawChunk : new makeUint8Array(rawChunk);
                    if (taByteLengthOf(u8) > 0) {
                        controller.enqueue(u8);
                    }
                }
                if (isDone) {
                    closed = true;
                    stopAbortSubscription();
                    controller.close();
                }
            },
            cancel(reason) {
                if (closed || cancelled) return;
                cancelled = true;
                stopAbortSubscription();
                try {
                    hostWebFetchCancel(bodyId);
                } catch (_ignored) {}
                if (pendingAbortReject !== null) {
                    const rej = pendingAbortReject;
                    pendingAbortReject = null;
                    rej(reason);
                }
            },
        }, { highWaterMark: 1 });
    }

    async function fetch(input, init = undefined) {
        const req = new Request(input, init);
        const reqState = requireRequestState(req);
        const signal = reqState.signal;

        if (signal && getSignalAborted(signal)) {
            throw getSignalReason(signal);
        }

        const parsed = new URL(reqState.url);
        if (parsed.protocol === "data:") {
            const dataRes = parseDataUrl(reqState.url);
            if (signal && getSignalAborted(signal)) {
                throw getSignalReason(signal);
            }
            return buildInternalResponse({
                status: 200,
                statusText: "OK",
                headers: createImmutableHeaders([["content-type", dataRes.mimeType]]),
                url: reqState.url,
                redirected: false,
                type: "basic",
                bodyBytes: reqState.method === "HEAD" ? null : dataRes.bytes,
            });
        }

        if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
            throw new makeTypeError(`Unsupported URL scheme: ${parsed.protocol}`);
        }

        if (typeof hostWebFetchStart !== "function" || !hostWebFetchAvailable) {
            throw new makeTypeError("fetch is not available in this build");
        }

        let bodyBytes = null;
        if (!reqState.body.isNull) {
            bodyBytes = takeByteBox(await consumeBodyBytes(reqState.body, signal));
        }
        if (signal && getSignalAborted(signal)) {
            throw getSignalReason(signal);
        }

        const headerState = requireHeadersState(reqState.headers);
        const headerPairs = cloneHeadersPairs(headerState, true);
        const requestId = nextWebFetchRequestId;
        nextWebFetchRequestId += 1;
        if (nextWebFetchRequestId > 0x7fffffff) {
            nextWebFetchRequestId = 1;
        }

        let result;
        if (signal) {
            let rejectOnAbort = null;
            const abortPromise = new makePromise((_resolve, reject) => {
                rejectOnAbort = reject;
            });
            abortPromise.catch(() => {});
            let cancelled = false;
            const onAbort = () => {
                if (cancelled) return;
                cancelled = true;
                if (typeof hostWebFetchCancel === "function") {
                    try {
                        hostWebFetchCancel(requestId);
                    } catch (_ignored) {}
                }
                if (rejectOnAbort !== null) {
                    const rej = rejectOnAbort;
                    rejectOnAbort = null;
                    rej(getSignalReason(signal));
                }
            };
            const unsubStartAbort = subscribeInternalAbort(signal, onAbort);
            const transportPromise = hostWebFetchStart(
                reqState.url,
                reqState.method,
                headerPairs,
                bodyBytes,
                reqState.redirect,
                requestId,
            );
            try {
                result = await makePromise.race([transportPromise, abortPromise]);
            } catch (err) {
                if (getSignalAborted(signal)) {
                    throw getSignalReason(signal);
                }
                throw err;
            } finally {
                unsubStartAbort();
                transportPromise.catch(() => {});
            }
        } else {
            result = await hostWebFetchStart(
                reqState.url,
                reqState.method,
                headerPairs,
                bodyBytes,
                reqState.redirect,
                requestId,
            );
        }

        if (signal && getSignalAborted(signal)) {
            if (result && result.bodyId !== null && result.bodyId !== undefined) {
                try {
                    hostWebFetchCancel(result.bodyId);
                } catch (_ignored) {}
            }
            throw getSignalReason(signal);
        }

        const respHeaders = new Headers();
        const respHeaderState = requireHeadersState(respHeaders);
        const rawPairs = result.headers || [];
        for (let i = 0; i < rawPairs.length; i++) {
            const pair = rawPairs[i];
            if (pair && pair.length === 2) {
                try {
                    appendHeaderToState(respHeaderState, pair[0], pair[1], false);
                } catch (_ignored) {
                    // Ignore malformed wire header rather than breaking valid response.
                }
            }
        }
        respHeaderState.immutable = true;

        const isNullBodyStatus = reqState.method === "HEAD" || setHas(NULL_BODY_STATUSES, result.status);
        const hasBodyStream = !isNullBodyStatus
            && result.bodyId !== null
            && result.bodyId !== undefined;
        if (!hasBodyStream && result.bodyId !== null && result.bodyId !== undefined) {
            try {
                hostWebFetchCancel(result.bodyId);
            } catch (_ignored) {}
        }

        let bodyStream = null;
        if (hasBodyStream) {
            bodyStream = makeFetchBodyStream(result.bodyId, signal);
        } else if (!isNullBodyStatus && !!(result.emptyBody)) {
            bodyStream = makeClosedEmptyStream();
        }

        return buildInternalResponse({
            status: result.status,
            statusText: result.statusText || "",
            headers: respHeaders,
            url: result.url || reqState.url,
            redirected: !!(result.redirected),
            type: "basic",
            bodyBytes: null,
            bodyStream,
        });
    }

    return objectFreeze({
        Headers,
        File,
        FormData,
        Request,
        Response,
        fetch,
        bindAbort: bindWebAbort,
        subscribeAbortAlgorithm(signal, callback) {
            if (!signal || !addAbortAlgo || typeof callback !== "function") return null;
            if (!addAbortAlgo(signal, callback)) return null;
            return () => {
                if (removeAbortAlgo) removeAbortAlgo(signal, callback);
            };
        },
        subscribeSocketAbort,
        inspectWebResponseBody,
        newAbortController: () => new webAbortControllerCtor(),
    });
    })();
