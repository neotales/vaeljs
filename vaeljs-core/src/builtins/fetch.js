// The `vael:fetch` built-in module factory, evaluated inside `vael.js` only when
// the `vael-fetch` Cargo feature is enabled.
function createVaelFetch(deps) {
    "use strict";

    const ops = deps.ops;
    const opFetchSync = ops.op_vael_fetch_sync;
    const opFetchAsync = ops.op_vael_fetch_async;
    const opDownloadSync = ops.op_vael_fetch_download_sync;
    const opDownloadStart = ops.op_vael_fetch_download_start;
    const opDownloadNext = ops.op_vael_fetch_download_next;
    const opDownloadClose = ops.op_vael_fetch_download_close;
    const opDecodeUtf8 = ops.op_vael_fetch_decode_utf8;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeUint8Array =
        typeof deps.makeUint8Array === "function" ? deps.makeUint8Array : Uint8Array;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectCreate = Object.create;
    const hasOwn = Object.hasOwn;
    const jsonParse = JSON.parse;
    const stringToLowerCase =
        typeof deps.stringToLowerCase === "function"
            ? deps.stringToLowerCase
            : Function.prototype.call.bind(String.prototype.toLowerCase);

    const typedArrayProto = getPrototypeOf(makeUint8Array.prototype);
    const typedArraySet =
        typeof deps.uint8Set === "function"
            ? deps.uint8Set
            : Function.prototype.call.bind(makeUint8Array.prototype.set);
    const typedArrayIndexOf =
        typeof deps.typedArrayIndexOf === "function"
            ? deps.typedArrayIndexOf
            : Function.prototype.call.bind(typedArrayProto.indexOf);
    const typedArrayByteLength =
        typeof deps.taByteLength === "function"
            ? deps.taByteLength
            : Function.prototype.call.bind(
                  getOwnPropertyDescriptor(typedArrayProto, "byteLength").get,
              );

    const fetchResponseToken = Symbol("vaeljs.fetch.Response");

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function copyBytes(bytes) {
        typedArrayIndexOf(bytes, 0, 1 / 0);
        const len = typedArrayByteLength(bytes);
        const copy = new makeUint8Array(len);
        typedArraySet(copy, bytes);
        return copy;
    }

    function buildCollapsedHeadersRecord(pairs) {
        const record = objectCreate(null);
        for (let i = 0; i < pairs.length; i += 1) {
            const name = stringToLowerCase(pairs[i][0]);
            const val = pairs[i][1];
            if (hasOwn(record, name)) {
                const sep = name === "cookie" ? "; " : ", ";
                defineOwn(record, name, record[name] + sep + val, true, true);
            } else {
                defineOwn(record, name, val, true, true);
            }
        }
        return freeze(record);
    }

    /**
     * Error thrown by `vael:fetch` operations for URL, option, SSRF, network,
     * timeout, HTTP status, checksum, I/O, UTF-8, or JSON failures.
     */
    class FetchError extends makeError {
        constructor(code, message, status, url) {
            super(message);
            defineOwn(this, "name", "FetchError", false, true);
            defineOwn(this, "code", code, true, false);
            if (status !== undefined) {
                defineOwn(this, "status", status, true, false);
            }
            if (url !== undefined) {
                defineOwn(this, "url", url, true, false);
            }
        }
    }
    freeze(FetchError.prototype);
    freeze(FetchError);

    function throwFetch(outcome) {
        if (outcome.name === "TypeError") {
            throw new makeTypeError(outcome.message);
        }
        throw new FetchError(outcome.code, outcome.message, outcome.status, outcome.url);
    }

    /**
     * Immutable HTTP response returned by `fetch` and `fetchSync`.
     */
    class FetchResponse {
        #status;
        #statusText;
        #ok;
        #url;
        #redirected;
        #rawHeaders;
        #headersRecord;
        #bodyBytes;

        constructor(token, data) {
            if (token !== fetchResponseToken) {
                throw new makeTypeError("FetchResponse cannot be constructed directly");
            }
            this.#status = data.status;
            this.#statusText = data.statusText;
            this.#ok = data.ok;
            this.#url = data.url;
            this.#redirected = data.redirected;
            const pairs = [];
            for (let i = 0; i < data.headers.length; i += 1) {
                defineOwn(
                    pairs,
                    pairs.length,
                    [stringToLowerCase(data.headers[i][0]), data.headers[i][1]],
                    true,
                    true,
                );
            }
            this.#rawHeaders = pairs;
            this.#headersRecord = buildCollapsedHeadersRecord(data.headers);
            this.#bodyBytes = data.body;
            freeze(this);
        }

        get status() {
            return this.#status;
        }

        get statusText() {
            return this.#statusText;
        }

        get ok() {
            return this.#ok;
        }

        get url() {
            return this.#url;
        }

        get redirected() {
            return this.#redirected;
        }

        get headers() {
            return this.#headersRecord;
        }

        get body() {
            return copyBytes(this.#bodyBytes);
        }

        /**
         * Case-insensitive lookup for a response header value.
         *
         * @param {string} name
         * @returns {string | undefined}
         */
        header(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("header takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            return hasOwn(this.#headersRecord, lower) ? this.#headersRecord[lower] : undefined;
        }

        /**
         * Return all response header values matching `name` case-insensitively.
         *
         * @param {string} name
         * @returns {string[]}
         */
        headerValues(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("headerValues takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            const out = [];
            for (let i = 0; i < this.#rawHeaders.length; i += 1) {
                const pair = this.#rawHeaders[i];
                if (pair[0] === lower) {
                    defineOwn(out, out.length, pair[1], true, true);
                }
            }
            return out;
        }

        /**
         * Return a fresh `Uint8Array` copy of the response body.
         *
         * @returns {Uint8Array}
         */
        bytes() {
            if (arguments.length !== 0) {
                throw new makeTypeError("bytes takes no arguments");
            }
            return copyBytes(this.#bodyBytes);
        }

        /**
         * Decode the response body as strict UTF-8 text.
         *
         * @returns {string}
         * @throws {FetchError} with `code` `VAEL_FETCH_INVALID_UTF8`.
         */
        text() {
            if (arguments.length !== 0) {
                throw new makeTypeError("text takes no arguments");
            }
            const res = opDecodeUtf8(this.#bodyBytes);
            if (!res.ok) throwFetch(res);
            return res.value;
        }

        /**
         * Parse the response body as JSON.
         *
         * @returns {unknown}
         * @throws {FetchError} with `code` `VAEL_FETCH_INVALID_JSON`.
         */
        json() {
            if (arguments.length !== 0) {
                throw new makeTypeError("json takes no arguments");
            }
            const res = opDecodeUtf8(this.#bodyBytes);
            if (!res.ok) throwFetch(res);
            try {
                return jsonParse(res.value);
            } catch (error) {
                const reason =
                    error && typeof error.message === "string" ? error.message : "invalid JSON";
                throw new FetchError(
                    "VAEL_FETCH_INVALID_JSON",
                    `response body is not valid JSON: ${reason}`,
                );
            }
        }
    }
    freeze(FetchResponse.prototype);
    freeze(FetchResponse);

    function freezeDownloadResult(raw) {
        return freeze({
            __proto__: null,
            path: raw.path,
            status: raw.status,
            url: raw.url,
            bytesWritten: raw.bytesWritten,
            sha256: raw.sha256,
            contentType: raw.contentType,
            etag: raw.etag,
        });
    }

    function extractOwnOnProgress(options) {
        if (options === undefined) return undefined;
        const desc = getOwnPropertyDescriptor(options, "onProgress");
        return desc !== undefined ? desc.value : undefined;
    }

    /**
     * Perform a synchronous SSRF-guarded HTTP/HTTPS request.
     *
     * @param {string} url
     * @param {object} [options]
     * @returns {FetchResponse}
     */
    function fetchSync(url, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("fetchSync takes one or two arguments");
        }
        const res = opFetchSync(url, options);
        if (!res.ok) throwFetch(res);
        return new FetchResponse(fetchResponseToken, res.value);
    }

    /**
     * Perform an asynchronous SSRF-guarded HTTP/HTTPS request on the blocking
     * pool without blocking V8's event loop.
     *
     * @param {string} url
     * @param {object} [options]
     * @returns {Promise<FetchResponse>}
     */
    async function fetch(url, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("fetch takes one or two arguments");
        }
        const res = await opFetchAsync(url, options);
        if (!res.ok) throwFetch(res);
        return new FetchResponse(fetchResponseToken, res.value);
    }

    /**
     * Synchronously stream an HTTP/HTTPS GET download to `destPath` atomically.
     *
     * @param {string} url
     * @param {string} destPath
     * @param {object} [options]
     * @returns {object}
     */
    function downloadSync(url, destPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("downloadSync takes two or three arguments");
        }
        const res = opDownloadSync(url, destPath, options);
        if (!res.ok) throwFetch(res);
        return freezeDownloadResult(res.value);
    }

    /**
     * Asynchronously stream an HTTP/HTTPS GET download to `destPath` atomically
     * on the blocking pool while delivering `onProgress` updates.
     *
     * @param {string} url
     * @param {string} destPath
     * @param {object} [options]
     * @returns {Promise<object>}
     */
    async function download(url, destPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("download takes two or three arguments");
        }
        const start = opDownloadStart(url, destPath, options);
        if (!start.ok) throwFetch(start);
        const rid = start.id;
        const onProgress = extractOwnOnProgress(options);
        try {
            while (true) {
                const ev = await opDownloadNext(rid);
                if (!ev.ok) throwFetch(ev);
                if (ev.kind === "progress") {
                    if (onProgress !== undefined) {
                        onProgress(
                            freeze({
                                __proto__: null,
                                bytesWritten: ev.value.bytesWritten,
                                totalBytes: ev.value.totalBytes,
                            }),
                        );
                    }
                } else if (ev.kind === "done") {
                    return freezeDownloadResult(ev.value);
                }
            }
        } finally {
            opDownloadClose(rid);
        }
    }


    const FETCH_URL_MAX_LEN = 2048;
    const SENSITIVE_QUERY_KEYS = freeze({
        __proto__: null,
        token: true,
        api_key: true,
        apikey: true,
        "api-key": true,
        sig: true,
        signature: true,
        secret: true,
        password: true,
        passwd: true,
        auth: true,
        access_token: true,
        "x-amz-security-token": true,
        "x-amz-signature": true,
        credential: true,
        key: true,
    });
    function scrubFetchUrl(raw) {
        let s;
        try {
            s = String(raw);
        } catch {
            return "";
        }
        if (s.length > FETCH_URL_MAX_LEN) {
            s = s.slice(0, FETCH_URL_MAX_LEN);
        }
        const schemeIdx = s.indexOf("://");
        if (schemeIdx !== -1) {
            const authStart = schemeIdx + 3;
            let authEnd = s.length;
            const slashIdx = s.indexOf("/", authStart);
            if (slashIdx !== -1 && slashIdx < authEnd) authEnd = slashIdx;
            const qIdx = s.indexOf("?", authStart);
            if (qIdx !== -1 && qIdx < authEnd) authEnd = qIdx;
            const hIdx = s.indexOf("#", authStart);
            if (hIdx !== -1 && hIdx < authEnd) authEnd = hIdx;
            const atIdx = s.lastIndexOf("@", authEnd - 1);
            if (atIdx >= authStart) {
                s = s.slice(0, authStart) + s.slice(atIdx + 1);
            }
        }
        const qStart = s.indexOf("?");
        if (qStart === -1) return s;
        const hashIdx = s.indexOf("#", qStart + 1);
        const qEnd = hashIdx === -1 ? s.length : hashIdx;
        const prefix = s.slice(0, qStart + 1);
        const query = s.slice(qStart + 1, qEnd);
        const suffix = hashIdx === -1 ? "" : s.slice(hashIdx);
        if (query.length === 0) return s;
        let out = "";
        let pos = 0;
        let changed = false;
        while (pos <= query.length) {
            const ampIdx = query.indexOf("&", pos);
            const segEnd = ampIdx === -1 ? query.length : ampIdx;
            const seg = query.slice(pos, segEnd);
            const eqIdx = seg.indexOf("=");
            if (eqIdx > 0) {
                const rawKey = seg.slice(0, eqIdx);
                let normKey = rawKey;
                if (normKey.indexOf("%") !== -1) {
                    try {
                        normKey = decodeURIComponent(normKey);
                    } catch {
                        // Keep raw key if percent-decoding fails.
                    }
                }
                if (SENSITIVE_QUERY_KEYS[normKey.toLowerCase()]) {
                    out += rawKey + "=[REDACTED]";
                    changed = true;
                } else {
                    out += seg;
                }
            } else {
                out += seg;
            }
            if (ampIdx === -1) break;
            out += "&";
            pos = ampIdx + 1;
        }
        return changed ? prefix + out + suffix : s;
    }

    // Zero-cost `vael:fetch` TracingChannel hook: when
    // `node:diagnostics_channel` subscribers exist (for example via
    // `vael:trace` `enableAutoInstrumentation()`), fetch operations are
    // traced as child spans; with no subscribers the cached channel is
    // only consulted and no context/message objects are allocated.
    let fetchTracingChannel = null;
    function vaelFetchChannel() {
        if (!fetchTracingChannel) {
            try {
                const dc = globalThis[Symbol.for("vael.diagnosticsChannelModule")];
                if (dc && typeof dc.TracingChannel === "function") {
                    fetchTracingChannel = new dc.TracingChannel("vael:fetch");
                }
            } catch {
                fetchTracingChannel = null;
            }
        }
        return fetchTracingChannel && fetchTracingChannel.hasSubscribers
            ? fetchTracingChannel
            : null;
    }
    function tracedFetchSync() {
        const channel = vaelFetchChannel();
        const args = arguments;
        if (!channel) return fetchSync.apply(null, args);
        return channel.traceSync(() => fetchSync.apply(null, args), { url: scrubFetchUrl(args[0]) });
    }
    function tracedFetch() {
        const channel = vaelFetchChannel();
        const args = arguments;
        if (!channel) return fetch.apply(null, args);
        return channel.tracePromise(() => fetch.apply(null, args), { url: scrubFetchUrl(args[0]) });
    }

    return freeze({
        FetchError,
        download,
        downloadSync,
        fetch: tracedFetch,
        fetchSync: tracedFetchSync,
    });
}
