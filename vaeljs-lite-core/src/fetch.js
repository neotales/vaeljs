function createVaelFetch(host) {
    "use strict";

    const boot = host.boot;
    const makeError = Error;
    const makeTypeError = TypeError;
    const makeString = String;
    const makeUint8Array = boot ? boot.makeUint8Array : Uint8Array;
    const freeze = boot ? boot.objectFreeze : Object.freeze;
    const defineProperty = boot ? boot.objectDefineProperty : Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectCreate = boot ? boot.objectCreate : Object.create;
    const callBind = boot ? null : Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = boot ? null : (fn) => callBind(Function.prototype.call, fn);
    const hasOwn = boot ? boot.hasOwn : fnCallBind(Object.prototype.hasOwnProperty);
    const jsonParse = boot ? boot.jsonParse : JSON.parse;
    const stringToLowerCase = boot ? boot.strLower : fnCallBind(String.prototype.toLowerCase);

    const typedArrayProto = boot ? null : getPrototypeOf(makeUint8Array.prototype);
    const typedArraySet = boot ? boot.uint8Set : fnCallBind(typedArrayProto.set);
    const typedArrayByteLength = boot
        ? boot.taByteLength
        : fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "byteLength").get);
    const typedArrayToStringTag = boot
        ? boot.taTag
        : fnCallBind(getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get);
    const typedArrayIndexOf = boot ? boot.taIndexOf : fnCallBind(typedArrayProto.indexOf);

    const makeWeakMap = boot ? boot.makeWeakMap : WeakMap;
    const weakMapGet = boot ? boot.weakMapGet : fnCallBind(makeWeakMap.prototype.get);
    const weakMapSet = boot ? boot.weakMapSet : fnCallBind(makeWeakMap.prototype.set);
    const PromiseCtor = boot ? boot.Promise : Promise;
    const promiseThen = boot ? boot.promiseThen : fnCallBind(PromiseCtor.prototype.then);

    const hostFetchSync = host.fetchSync;
    const hostFetchStart = host.fetchStart;
    const hostDownloadSync = host.downloadSync;
    const hostDownloadStart = host.downloadStart;
    const hostCancelOp = host.cancelOp;
    const hostDecodeUtf8Strict = host.decodeUtf8Strict;

    const responseBytes = new makeWeakMap();
    const responseHeaders = new makeWeakMap();
    const responseRawHeaders = new makeWeakMap();

    function defineOwn(target, key, value, enumerable = true, writable = true, configurable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        defineProperty(target, key, desc);
    }

    function copyBytes(bytes) {
        let tag;
        try {
            tag = typedArrayToStringTag(bytes);
        } catch {
            throw new makeTypeError("value must be a Uint8Array");
        }
        if (tag !== "Uint8Array") {
            throw new makeTypeError("value must be a Uint8Array");
        }
        typedArrayIndexOf(bytes, 0, 1 / 0);
        const len = typedArrayByteLength(bytes);
        const copy = new makeUint8Array(len);
        typedArraySet(copy, bytes);
        return copy;
    }

    function buildCollapsedHeadersRecord(pairs) {
        const record = objectCreate(null);
        for (let i = 0; i < pairs.length; i++) {
            const pair = pairs[i];
            const name = stringToLowerCase(pair[0]);
            const val = pair[1];
            if (hasOwn(record, name)) {
                const sep = name === "cookie" ? "; " : ", ";
                defineOwn(record, name, record[name] + sep + val, true, true);
            } else {
                defineOwn(record, name, val, true, true);
            }
        }
        return freeze(record);
    }

    class FetchError extends makeError {
        constructor(code = "VAEL_FETCH_NETWORK", message = "", status = undefined, url = undefined) {
            super(message === undefined ? "" : makeString(message));
            defineOwn(this, "name", "FetchError", false, true);
            defineOwn(
                this,
                "code",
                code === undefined ? "VAEL_FETCH_NETWORK" : makeString(code),
                true,
                false,
            );
            if (status !== undefined) {
                defineOwn(this, "status", status, true, false);
            }
            if (url !== undefined) {
                defineOwn(this, "url", makeString(url), true, false);
            }
        }
    }
    freeze(FetchError.prototype);
    freeze(FetchError);

    function makeFetchError(err) {
        if (hasOwn(err, "aborted") && err.aborted === true) {
            return hasOwn(err, "reason") && err.reason !== undefined
                ? err.reason
                : new FetchError("VAEL_FETCH_ABORTED", "request aborted");
        }
        return new FetchError(
            hasOwn(err, "code") ? err.code : undefined,
            hasOwn(err, "message") ? err.message : undefined,
            hasOwn(err, "status") ? err.status : undefined,
            hasOwn(err, "url") ? err.url : undefined,
        );
    }

    function abortReasonFrom(signal) {
        try {
            if (signal !== undefined && signal !== null && signal.reason !== undefined) {
                return signal.reason;
            }
        } catch {
            // Ignore getter failures during abort formatting.
        }
        return new FetchError("VAEL_FETCH_ABORTED", "request aborted");
    }

    function buildFetchResponse(res) {
        const rawPairs = [];
        for (let i = 0; i < res.headers.length; i++) {
            const pair = res.headers[i];
            defineOwn(
                rawPairs,
                rawPairs.length,
                [stringToLowerCase(pair[0]), pair[1]],
                true,
                true,
            );
        }
        const headersRecord = buildCollapsedHeadersRecord(res.headers);
        return new FetchResponse(
            res.status,
            res.statusText,
            res.isOk,
            res.url,
            res.redirected,
            headersRecord,
            rawPairs,
            res.body,
        );
    }

    function buildDownloadResult(res) {
        const out = objectCreate(null);
        defineOwn(out, "path", res.path, true, false);
        defineOwn(out, "status", res.status, true, false);
        defineOwn(out, "url", res.url, true, false);
        defineOwn(out, "bytesWritten", res.bytesWritten, true, false);
        defineOwn(out, "sha256", res.sha256, true, false);
        defineOwn(out, "contentType", res.contentType, true, false);
        defineOwn(out, "etag", res.etag, true, false);
        return freeze(out);
    }

    class FetchResponse {
        constructor(status, statusText, ok, url, redirected, headersRecord, rawPairs, rawBody) {
            weakMapSet(responseBytes, this, rawBody);
            weakMapSet(responseHeaders, this, headersRecord);
            weakMapSet(responseRawHeaders, this, rawPairs);
            defineOwn(this, "status", status, true, false);
            defineOwn(this, "statusText", statusText, true, false);
            defineOwn(this, "ok", ok, true, false);
            defineOwn(this, "url", url, true, false);
            defineOwn(this, "redirected", redirected, true, false);
            defineOwn(this, "headers", headersRecord, true, false);
            const bodyDesc = objectCreate(null);
            bodyDesc.get = function body() {
                const bytes = weakMapGet(responseBytes, this);
                if (bytes === undefined) {
                    throw new makeTypeError("invalid FetchResponse receiver");
                }
                return copyBytes(bytes);
            };
            bodyDesc.enumerable = true;
            bodyDesc.configurable = true;
            defineProperty(this, "body", bodyDesc);
            freeze(this);
        }

        header(name) {
            const headers = weakMapGet(responseHeaders, this);
            if (headers === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            return hasOwn(headers, lower) ? headers[lower] : undefined;
        }

        headerValues(name) {
            const pairs = weakMapGet(responseRawHeaders, this);
            if (pairs === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            if (arguments.length !== 1) {
                throw new makeTypeError("headerValues takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            const out = [];
            for (let i = 0; i < pairs.length; i++) {
                const pair = pairs[i];
                if (pair[0] === lower) {
                    defineOwn(out, out.length, pair[1], true, true);
                }
            }
            return out;
        }

        bytes() {
            const raw = weakMapGet(responseBytes, this);
            if (raw === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            return copyBytes(raw);
        }

        text() {
            const raw = weakMapGet(responseBytes, this);
            if (raw === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            const res = hostDecodeUtf8Strict(raw);
            if (!res.ok) {
                throw makeFetchError(res);
            }
            return res.text;
        }

        json() {
            const raw = weakMapGet(responseBytes, this);
            if (raw === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            const decoded = hostDecodeUtf8Strict(raw);
            if (!decoded.ok) {
                throw makeFetchError(decoded);
            }
            try {
                return jsonParse(decoded.text);
            } catch (err) {
                const msg = err && typeof err.message === "string"
                    ? `response body is not valid JSON: ${err.message}`
                    : "response body is not valid JSON";
                throw new FetchError("VAEL_FETCH_INVALID_JSON", msg);
            }
        }
    }
    // Prevent Promise resolution (Get(response, "then")) from walking up to Object.prototype.then.
    defineOwn(FetchResponse.prototype, "then", undefined, false, false, false);
    freeze(FetchResponse.prototype);
    freeze(FetchResponse);

    function cleanupAbortListener(signal, onAbort) {
        if (
            signal !== undefined &&
            signal !== null &&
            onAbort !== undefined &&
            typeof signal.removeEventListener === "function"
        ) {
            signal.removeEventListener("abort", onAbort);
        }
    }

    // Deliver the resolved host outcome into a pristine bootstrap Promise without
    // returning the response or intermediate payload to any species-selected promise.
    function resolveHostPromise(started, options, buildResult, resolve, reject) {
        let signal = undefined;
        let onAbort = undefined;
        let listenerAttempted = false;
        let settled = false;
        try {
            // Short-circuit SpeciesConstructor(started.promise, %Promise%) at Step 2 so
            // promiseThen never reads mutable Promise[Symbol.species].
            defineOwn(started.promise, "constructor", undefined, false, false, false);
            promiseThen(
                started.promise,
                (res) => {
                    if (settled) {
                        return;
                    }
                    settled = true;
                    let value;
                    try {
                        try {
                            if (!res.ok) {
                                throw makeFetchError(res);
                            }
                            value = buildResult(res);
                        } finally {
                            if (listenerAttempted) {
                                cleanupAbortListener(signal, onAbort);
                            }
                        }
                    } catch (err) {
                        reject(err);
                        return;
                    }
                    resolve(value);
                },
                (err) => {
                    if (settled) {
                        return;
                    }
                    settled = true;
                    try {
                        if (listenerAttempted) {
                            cleanupAbortListener(signal, onAbort);
                        }
                    } catch (cleanupErr) {
                        reject(cleanupErr);
                        return;
                    }
                    reject(err);
                },
            );
        } catch (err) {
            hostCancelOp(started.opId, err, true);
            if (!settled) {
                settled = true;
                reject(err);
            }
            return;
        }

        if (!started.hasSignal) {
            return;
        }
        try {
            signal = options.signal;
            onAbort = function () {
                hostCancelOp(started.opId, abortReasonFrom(signal));
            };
            listenerAttempted = true;
            signal.addEventListener("abort", onAbort, { once: true });
        } catch (regErr) {
            try {
                if (listenerAttempted) {
                    cleanupAbortListener(signal, onAbort);
                }
            } catch {
                // Ignore cleanup errors during failed abort-listener registration.
            }
            hostCancelOp(started.opId, regErr, true);
            if (!settled) {
                settled = true;
                reject(regErr);
            }
        }
    }

    function fetchSync(url, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("fetchSync takes one or two arguments");
        }
        if (typeof url !== "string") {
            throw new makeTypeError("url must be a string");
        }
        const res = hostFetchSync(url, options);
        if (!res.ok) {
            throw makeFetchError(res);
        }
        return buildFetchResponse(res);
    }

    function fetch(url, options) {
        const argc = arguments.length;
        return new PromiseCtor((resolve, reject) => {
            if (argc < 1 || argc > 2) {
                throw new makeTypeError("fetch takes one or two arguments");
            }
            if (typeof url !== "string") {
                throw new makeTypeError("url must be a string");
            }
            const started = hostFetchStart(url, options);
            if (!started.ok) {
                throw makeFetchError(started);
            }
            resolveHostPromise(started, options, buildFetchResponse, resolve, reject);
        });
    }

    function downloadSync(url, destPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("downloadSync takes two or three arguments");
        }
        if (typeof url !== "string") {
            throw new makeTypeError("url must be a string");
        }
        if (typeof destPath !== "string") {
            throw new makeTypeError("destPath must be a string");
        }
        const res = hostDownloadSync(url, destPath, options);
        if (!res.ok) {
            throw makeFetchError(res);
        }
        return buildDownloadResult(res);
    }

    function download(url, destPath, options) {
        const argc = arguments.length;
        return new PromiseCtor((resolve, reject) => {
            if (argc < 2 || argc > 3) {
                throw new makeTypeError("download takes two or three arguments");
            }
            if (typeof url !== "string") {
                throw new makeTypeError("url must be a string");
            }
            if (typeof destPath !== "string") {
                throw new makeTypeError("destPath must be a string");
            }
            const started = hostDownloadStart(url, destPath, options);
            if (!started.ok) {
                throw makeFetchError(started);
            }
            resolveHostPromise(started, options, buildDownloadResult, resolve, reject);
        });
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

    const mod = objectCreate(null);
    defineOwn(mod, "FetchError", FetchError, true, false);
    defineOwn(mod, "download", download, true, false);
    defineOwn(mod, "downloadSync", downloadSync, true, false);
    defineOwn(mod, "fetch", tracedFetch, true, false);
    defineOwn(mod, "fetchSync", tracedFetchSync, true, false);
    return freeze(mod);
}
