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
    const opDownloadTimedOut =
        typeof ops.op_vael_fetch_download_timed_out === "function"
            ? ops.op_vael_fetch_download_timed_out
            : null;
    const opDownloadAck =
        typeof ops.op_vael_fetch_download_ack === "function"
            ? ops.op_vael_fetch_download_ack
            : null;
    const opDownloadClose = ops.op_vael_fetch_download_close;
    const opDecodeUtf8 = ops.op_vael_fetch_decode_utf8;
    const opCancelToken = ops.op_vael_fetch_cancel_token;
    const opCancel = ops.op_vael_fetch_cancel;
    const opCancelClose = ops.op_vael_fetch_cancel_close;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeUint8Array =
        typeof deps.makeUint8Array === "function" ? deps.makeUint8Array : Uint8Array;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getOwnPropertyNames = Object.getOwnPropertyNames;
    const getOwnPropertySymbols = Object.getOwnPropertySymbols;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectCreate = Object.create;
    const hasOwn = Object.hasOwn;
    // Captured at factory evaluation (bootstrap bag when present), never
    // the mutable `Array.isArray` global looked up at call time.
    const arrayIsArray =
        typeof deps.arrayIsArray === "function" ? deps.arrayIsArray : Array.isArray;
    const jsonParse = JSON.parse;
    const stringToLowerCase =
        typeof deps.stringToLowerCase === "function"
            ? deps.stringToLowerCase
            : Function.prototype.call.bind(String.prototype.toLowerCase);
    const stringIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const stringTrim = Function.prototype.call.bind(String.prototype.trim);
    const abortSignalAdd =
        typeof AbortSignal === "function"
            ? Function.prototype.call.bind(AbortSignal.prototype.addEventListener)
            : null;
    const abortSignalRemove =
        typeof AbortSignal === "function"
            ? Function.prototype.call.bind(AbortSignal.prototype.removeEventListener)
            : null;
    const isProxyNative =
        typeof deps.isProxy === "function"
            ? deps.isProxy
            : ops && typeof ops.op_vael_fetch_is_proxy === "function"
              ? ops.op_vael_fetch_is_proxy
              : null;

    function isNativeProxy(value) {
        return isProxyNative !== null
            && value !== null
            && (typeof value === "object" || typeof value === "function")
            ? !!isProxyNative(value)
            : false;
    }

    function ownDataValue(desc) {
        // `hasOwn`, never `"x" in desc` or bare reads: a polluted
        // `Object.prototype` carrying `get`/`set`/`value` must not
        // be mistaken for the descriptor's own fields.
        return desc !== undefined
            && desc !== null
            && !hasOwn(desc, "get")
            && !hasOwn(desc, "set")
            && hasOwn(desc, "value")
            ? desc.value
            : undefined;
    }

    function ownAccessorGet(desc) {
        return desc !== undefined && desc !== null && hasOwn(desc, "get")
            ? desc.get
            : undefined;
    }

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
                  ownAccessorGet(getOwnPropertyDescriptor(typedArrayProto, "byteLength")),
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
            if (name === "set-cookie") {
                if (!hasOwn(record, name)) {
                    defineOwn(record, name, val, true, true);
                }
                continue;
            }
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
        #textCache;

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
            if (this.#textCache !== undefined) return this.#textCache;
            const res = opDecodeUtf8(this.#bodyBytes, this.header("content-type"));
            if (!res.ok) throwFetch(res);
            this.#textCache = res.value;
            return this.#textCache;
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
            const text = this.text();
            try {
                return jsonParse(text);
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
    defineProperty(FetchResponse.prototype, "then", {
        __proto__: null,
        value: undefined,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    freeze(FetchResponse.prototype);
    freeze(FetchResponse);

    const signalState = typeof deps.signalState === "function" ? deps.signalState : null;
    const signalSubscribe = typeof deps.signalSubscribe === "function" ? deps.signalSubscribe : null;

    function abortReason(signal) {
        // Pristine bootstrap state first: a guest-shadowed
        // `signal.reason` own property must never replace the real
        // abort reason of a native AbortSignal.
        if (signal && signalState) {
            const state = signalState(signal);
            if (state && typeof state === "object" && state.reason !== undefined) return state.reason;
        }
        if (signal && signal.reason !== undefined) return signal.reason;
        const err = new makeError("This operation was aborted");
        defineOwn(err, "name", "AbortError", true, true);
        return err;
    }

    // Settlement-time aborted check via the bootstrap-captured
    // private `signalState` hook whenever it recognizes the signal
    // — never the mutable public `signal.aborted` / `signal.reason`,
    // which guest code can shadow on a native AbortSignal instance
    // to suppress (or fake) cancellation after dispatch.
    function throwIfSignalAborted(signal) {
        if (signal === undefined || signal === null) return;
        if (signalState) {
            const state = signalState(signal);
            if (state && typeof state === "object") {
                if (state.aborted === true) throw state.reason;
                return;
            }
        }
        if (signal.aborted === true) throw abortReason(signal);
    }

    function addAbortListener(signal, fn) {
        if (abortSignalAdd && signal instanceof AbortSignal) {
            abortSignalAdd(signal, "abort", fn);
            return;
        }
        signal.addEventListener("abort", fn);
    }

    function removeAbortListener(signal, fn) {
        if (!signal || !fn) return;
        if (abortSignalRemove && signal instanceof AbortSignal) {
            abortSignalRemove(signal, "abort", fn);
            return;
        }
        if (typeof signal.removeEventListener === "function") {
            signal.removeEventListener("abort", fn);
        }
    }

    function ownSignal(options) {
        if (!options || typeof options !== "object" || isNativeProxy(options)) return undefined;
        return ownDataValue(getOwnPropertyDescriptor(options, "signal"));
    }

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
        if (options === undefined || options === null || typeof options !== "object") return undefined;
        if (isNativeProxy(options)) return undefined;
        return ownDataValue(getOwnPropertyDescriptor(options, "onProgress"));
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
        const signal = ownSignal(options);
        if (signal !== undefined && signal !== null) {
            if (signalState) {
                const state = signalState(signal);
                if (!state || typeof state !== "object") {
                    throw new makeTypeError("options.signal must be an AbortSignal");
                }
                if (state.aborted === true) throw state.reason;
            } else if (typeof signal !== "object" || signal.aborted === undefined) {
                throw new makeTypeError("options.signal must be an AbortSignal");
            } else if (signal.aborted === true) {
                throw abortReason(signal);
            }
        }
        const cancelId = opCancelToken();
        let unsubscribe;
        try {
            if (signal) {
                const onAbort = () => opCancel(cancelId);
                if (signalSubscribe) {
                    unsubscribe = signalSubscribe(signal, onAbort);
                } else {
                    addAbortListener(signal, onAbort);
                    unsubscribe = () => removeAbortListener(signal, onAbort);
                }
            }
            const res = await opFetchAsync(url, options, cancelId);
            throwIfSignalAborted(signal);
            if (!res.ok) throwFetch(res);
            return new FetchResponse(fetchResponseToken, res.value);
        } finally {
            if (typeof unsubscribe === "function") unsubscribe();
            opCancelClose(cancelId);
        }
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
        const signal = ownSignal(options);
        if (signal !== undefined && signal !== null) {
            if (signalState) {
                const state = signalState(signal);
                if (!state || typeof state !== "object") {
                    throw new makeTypeError("options.signal must be an AbortSignal");
                }
                if (state.aborted === true) throw state.reason;
            } else if (typeof signal !== "object" || signal.aborted === undefined) {
                throw new makeTypeError("options.signal must be an AbortSignal");
            } else if (signal.aborted === true) {
                throw abortReason(signal);
            }
        }
        const start = opDownloadStart(url, destPath, options);
        if (!start.ok) throwFetch(start);
        const rid = start.id;
        const onProgress = extractOwnOnProgress(options);
        let unsubscribe;
        try {
            if (signal) {
                const onAbort = () => opDownloadClose(rid);
                if (signalSubscribe) {
                    unsubscribe = signalSubscribe(signal, onAbort);
                } else {
                    addAbortListener(signal, onAbort);
                    unsubscribe = () => removeAbortListener(signal, onAbort);
                }
            }
            while (true) {
                const ev = await opDownloadNext(rid);
                if (!ev.ok) {
                    throwIfSignalAborted(signal);
                    throwFetch(ev);
                }
                if (ev.kind === "progress") {
                    if (onProgress !== undefined) {
                        // Pre-callback check serialized under the
                        // Rust ack Mutex+deadline: if already
                        // `TimedOut` (or at/after the ack deadline
                        // while still `Pending`) SKIP invoking
                        // `onProgress` entirely — the worker returns
                        // `FetchError::Timeout` and the next loop
                        // iteration surfaces it.
                        let ackTimedOut = false;
                        if (opDownloadTimedOut !== null) {
                            try { ackTimedOut = opDownloadTimedOut(rid) === true; } catch { ackTimedOut = false; }
                        }
                        if (!ackTimedOut) {
                            let cbErr = null;
                            let cbThrew = false;
                            try {
                                onProgress(
                                    freeze({
                                        __proto__: null,
                                        bytesWritten: ev.value.bytesWritten,
                                        totalBytes: ev.value.totalBytes,
                                    }),
                                );
                            } catch (err) {
                                cbThrew = true;
                                cbErr = err;
                            }
                            // Atomic post-callback decision: the ack
                            // op records the outcome under the same
                            // Mutex the worker resolves against and
                            // returns `timed_out`. Timeout wins at or
                            // after the deadline (suppress any
                            // callback exception, drain the worker's
                            // `FetchError::Timeout`); a decision
                            // recorded strictly before the deadline
                            // is honored (callback error propagates).
                            if (opDownloadAck !== null) {
                                try { ackTimedOut = opDownloadAck(rid, !cbThrew) === true; } catch { ackTimedOut = false; }
                            } else if (opDownloadTimedOut !== null) {
                                try { ackTimedOut = opDownloadTimedOut(rid) === true; } catch { ackTimedOut = false; }
                            }
                            if (ackTimedOut) {
                                // Drain the terminal result (Rust
                                // drops any remaining progress) and
                                // reject with `VAEL_FETCH_TIMEOUT`
                                // instead of masking it with a late
                                // callback exception (or success).
                                while (true) {
                                    const finalEv = await opDownloadNext(rid);
                                    if (!finalEv.ok) {
                                        throwIfSignalAborted(signal);
                                        throwFetch(finalEv);
                                    }
                                    if (finalEv.kind === "done") {
                                        const doneUrl = finalEv.value ? finalEv.value.url : undefined;
                                        throw new FetchError(
                                            "VAEL_FETCH_TIMEOUT",
                                            `request timed out for ${doneUrl}`,
                                            undefined,
                                            doneUrl,
                                        );
                                    }
                                    // Stale progress while draining:
                                    // never invoke `onProgress` again.
                                }
                            }
                            if (cbThrew) throw cbErr;
                        }
                    }
                } else if (ev.kind === "done") {
                    throwIfSignalAborted(signal);
                    return freezeDownloadResult(ev.value);
                }
            }
        } finally {
            if (typeof unsubscribe === "function") unsubscribe();
            opDownloadClose(rid);
        }
    }


    // Private `vael:fetch` auto-instrumentation hook, wired at bootstrap
    // through `deps.fetchInstrumentation` (the same slot object handed to
    // `vael:trace`). No writable global is consulted and execution control
    // never leaves this wrapper: the handler only creates/finishes spans,
    // reports whether an allowlisted origin may receive a traceparent, and
    // runs the real fetch inside the child span context. It cannot wrap,
    // replace, or observe the fetch result.
    const fetchInstrumentationSlot = deps.fetchInstrumentation || null;

    function ownDataOption(options, key) {
        if (!options || typeof options !== "object" || isNativeProxy(options)) return undefined;
        return ownDataValue(getOwnPropertyDescriptor(options, key));
    }

    function isTraceHeaderName(name) {
        return typeof name === "string"
            && (stringToLowerCase(name) === "traceparent"
                || stringToLowerCase(name) === "tracestate");
    }

    // Native outbound header caps (`MAX_REQUEST_HEADERS` /
    // `MAX_REQUEST_HEADER_BYTES` in vaeljs-std). The trace-merge below
    // must enforce them BEFORE cloning the caller's header array or
    // lowercasing any header name: an over-cap caller (e.g. 10k
    // headers or one 10 MiB value) would otherwise make the merge
    // itself the allocation spike the caps exist to prevent, before
    // native validation ever rejects it.
    const TRACE_MERGE_MAX_HEADER_COUNT = 256;
    // Native byte cap is 64 KiB of UTF-8. JS string `.length` counts
    // UTF-16 code units, so every byte total below uses the
    // conservative UTF-8 upper bound (`utf16_len * 3`): a non-ASCII
    // name/value packs up to 3 UTF-8 bytes per code unit, and raw
    // UTF-16 length would undercount it against the native cap.
    const TRACE_MERGE_MAX_HEADER_BYTES = 64 * 1024;

    function utf8UpperBoundBytes(text) {
        return text.length * 3;
    }

    function ownOptionValue(options, key) {
        const desc = getOwnPropertyDescriptor(options, key);
        return desc !== undefined && hasOwn(desc, "value") ? desc.value : undefined;
    }

    // True only when `existing` is a well-formed string-pair/ record
    // header carrier that definitely exceeds the native caps. Reads
    // descriptors and string lengths only — never clones a value and
    // never lowercases a name. Malformed carriers return false so the
    // clone loop below applies its usual bail-out unchanged.
    function headersExceedNativeCaps(existing) {
        if (arrayIsArray(existing)) {
            if (existing.length > TRACE_MERGE_MAX_HEADER_COUNT) return true;
            if (getOwnPropertySymbols(existing).length !== 0) return false;
            let total = 0;
            for (let i = 0; i < existing.length; i += 1) {
                const desc = getOwnPropertyDescriptor(existing, i);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set")) return false;
                const pair = desc.value;
                if (isNativeProxy(pair) || !arrayIsArray(pair) || pair.length !== 2) return false;
                if (getOwnPropertySymbols(pair).length !== 0) return false;
                for (let j = 0; j < 2; j += 1) {
                    const pairDesc = getOwnPropertyDescriptor(pair, j);
                    if (pairDesc === undefined || !(hasOwn(pairDesc, "value")) || hasOwn(pairDesc, "get") || hasOwn(pairDesc, "set")) return false;
                }
                if (typeof pair[0] !== "string" || typeof pair[1] !== "string") return false;
                total += utf8UpperBoundBytes(pair[0]) + utf8UpperBoundBytes(pair[1]);
                if (total > TRACE_MERGE_MAX_HEADER_BYTES) return true;
            }
            return false;
        }
        if (existing !== null && typeof existing === "object") {
            const proto = getPrototypeOf(existing);
            if (proto !== Object.prototype && proto !== null) return false;
            const keys = getOwnPropertyNames(existing);
            if (keys.length > TRACE_MERGE_MAX_HEADER_COUNT) return true;
            let total = 0;
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                const desc = getOwnPropertyDescriptor(existing, key);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set") || desc.enumerable !== true) return false;
                if (typeof desc.value !== "string") return false;
                total += utf8UpperBoundBytes(key) + utf8UpperBoundBytes(desc.value);
                if (total > TRACE_MERGE_MAX_HEADER_BYTES) return true;
            }
            return false;
        }
        return false;
    }

    // Copy `options` (own data properties only) with `traceHeaders` merged
    // into its headers. A caller-supplied traceparent/tracestate (any
    // case, even malformed) is preserved UNTOUCHED — only names the caller
    // did not provide at all are injected — so native header validation
    // rejects bad caller values cleanly instead of masking them. Any irregularity (Proxy, accessor, non-enumerable
    // or symbol property, malformed headers carrier) returns the ORIGINAL
    // options unchanged so native validation rejects it identically whether
    // tracing is active or not; invalid inputs are never normalized.
    function withTraceHeaders(options, traceHeaders) {
        const traceNames = Object.keys(traceHeaders);
        if (traceNames.length === 0) return options;
        // Caller omitted the optional options object entirely: still inject
        // the trace headers into a fresh `{ headers: merged }` bag, exactly
        // as if an empty options object had been passed. (Only an
        // explicitly-passed non-plain/invalid value bails out unchanged
        // below, preserving native validation semantics identically.)
        if (options === undefined) {
            const mergedFresh = objectCreate(null);
            for (let ti = 0; ti < traceNames.length; ti += 1) {
                const name = traceNames[ti];
                defineOwn(mergedFresh, name, traceHeaders[name], true, true);
            }
            const fresh = {};
            defineOwn(fresh, "headers", mergedFresh, true, true);
            return fresh;
        }
        if (!options || typeof options !== "object" || isNativeProxy(options)) return options;
        const optionsProto = getPrototypeOf(options);
        if (optionsProto !== Object.prototype && optionsProto !== null) return options;
        if (getOwnPropertySymbols(options).length !== 0) return options;
        const optionKeys = getOwnPropertyNames(options);
        for (let oi = 0; oi < optionKeys.length; oi += 1) {
            const key = optionKeys[oi];
            const desc = getOwnPropertyDescriptor(options, key);
            if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set") || desc.enumerable !== true) {
                return options;
            }
        }
        // Null-prototype map instead of an Array: recording a caller
        // traceparent/tracestate must be completely immune to
        // `Array.prototype.push` (or index-setter) tampering — a poisoned
        // `push` that silently dropped the note would let tracing
        // overwrite the caller's header below.
        const callerTraceMap = objectCreate(null);
        let callerHasAuthorization = false;
        let callerHasUserAgent = false;
        let callerHasContentType = false;
        function noteCallerTrace(name) {
            if (typeof name !== "string") return;
            const lower = stringToLowerCase(name);
            if (lower === "authorization") callerHasAuthorization = true;
            if (lower === "user-agent") callerHasUserAgent = true;
            if (lower === "content-type") callerHasContentType = true;
            if (!isTraceHeaderName(name)) return;
            if (!hasOwn(callerTraceMap, lower)) {
                defineOwn(callerTraceMap, lower, true, true, true);
            }
        }
        function callerHasTrace(name) {
            return hasOwn(callerTraceMap, stringToLowerCase(name));
        }
        const headersDesc = getOwnPropertyDescriptor(options, "headers");
        const existing = headersDesc !== undefined && hasOwn(headersDesc, "value") ? headersDesc.value : undefined;
        let merged = null;
        // `headers: null` (or any non-plain-object/non-array carrier) is
        // never normalized into a trace-header object; native validation
        // must reject it identically with or without tracing.
        if (existing === null) {
            return options;
        } else if (existing === undefined) {
            merged = objectCreate(null);
        } else if (isNativeProxy(existing)) {
            return options;
        } else if (headersExceedNativeCaps(existing)) {
            // Already over the native header caps: do not clone or
            // lowercase anything here — pass the original options to
            // native validation, which returns the exact limit error.
            return options;
        } else if (arrayIsArray(existing)) {
            if (getOwnPropertySymbols(existing).length !== 0) return options;
            merged = [];
            for (let i = 0; i < existing.length; i += 1) {
                const desc = getOwnPropertyDescriptor(existing, i);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set")) return options;
                const pair = desc.value;
                if (isNativeProxy(pair) || !arrayIsArray(pair) || pair.length !== 2) return options;
                if (getOwnPropertySymbols(pair).length !== 0) return options;
                for (let j = 0; j < 2; j += 1) {
                    const pairDesc = getOwnPropertyDescriptor(pair, j);
                    if (pairDesc === undefined || !(hasOwn(pairDesc, "value")) || hasOwn(pairDesc, "get") || hasOwn(pairDesc, "set")) return options;
                }
                if (typeof pair[0] !== "string" || typeof pair[1] !== "string") return options;
                noteCallerTrace(pair[0]);
                defineOwn(merged, merged.length, [pair[0], pair[1]], true, true);
            }
        } else if (typeof existing === "object") {
            const proto = getPrototypeOf(existing);
            if (proto !== Object.prototype && proto !== null) return options;
            if (getOwnPropertySymbols(existing).length !== 0) return options;
            merged = objectCreate(null);
            const existingKeys = getOwnPropertyNames(existing);
            for (let ei = 0; ei < existingKeys.length; ei += 1) {
                const key = existingKeys[ei];
                const desc = getOwnPropertyDescriptor(existing, key);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set") || desc.enumerable !== true) return options;
                if (typeof desc.value !== "string") return options;
                noteCallerTrace(key);
                defineOwn(merged, key, desc.value, true, true);
            }
        } else {
            return options;
        }
        // Never push an otherwise-valid request over the native
        // header count/byte caps by injecting trace headers: if the
        // merged headers plus the trace headers we would actually
        // add exceed either cap, skip injection entirely and pass
        // the caller's original options through unchanged.
        {
            let mergedCount = 0;
            let mergedBytes = 0;
            if (arrayIsArray(merged)) {
                mergedCount = merged.length;
                for (let mi = 0; mi < merged.length; mi += 1) {
                    mergedBytes += utf8UpperBoundBytes(merged[mi][0]) + utf8UpperBoundBytes(merged[mi][1]);
                }
            } else {
                const mergedKeys = getOwnPropertyNames(merged);
                mergedCount = mergedKeys.length;
                for (let mi = 0; mi < mergedKeys.length; mi += 1) {
                    mergedBytes += utf8UpperBoundBytes(mergedKeys[mi]) + utf8UpperBoundBytes(merged[mergedKeys[mi]]);
                }
            }
            let injectionCount = 0;
            let injectionBytes = 0;
            for (let ti = 0; ti < traceNames.length; ti += 1) {
                const name = traceNames[ti];
                if (callerHasTrace(name)) continue;
                injectionCount += 1;
                injectionBytes += utf8UpperBoundBytes(name) + utf8UpperBoundBytes(traceHeaders[name]);
            }
            // Headroom for headers the NATIVE layer adds after this
            // merge (`prepare_headers` / `ensure_json_content_type` in
            // vaeljs-std): `Authorization` from `bearerToken`,
            // `User-Agent` from `userAgent` (or the built-in default
            // when `userAgent` is unset — only an explicit `null`
            // suppresses it), and `Content-Type` from `json`. Each is
            // suppressed when the caller already supplied that header.
            // Reserving their exact slot/byte cost keeps enabling
            // tracing from pushing an otherwise-valid request over
            // the native caps.
            let nativeCount = 0;
            let nativeBytes = 0;
            const bearerToken = ownOptionValue(options, "bearerToken");
            if (typeof bearerToken === "string" && !callerHasAuthorization) {
                nativeCount += 1;
                nativeBytes += "Authorization".length + "Bearer ".length + utf8UpperBoundBytes(bearerToken);
            }
            const userAgent = ownOptionValue(options, "userAgent");
            if (userAgent !== null && !callerHasUserAgent) {
                nativeCount += 1;
                nativeBytes += "User-Agent".length
                    + (typeof userAgent === "string" ? utf8UpperBoundBytes(userAgent) : 32);
            }
            if (ownOptionValue(options, "json") !== undefined && !callerHasContentType) {
                nativeCount += 1;
                nativeBytes += "Content-Type".length + "application/json; charset=utf-8".length;
            }
            if (
                mergedCount + injectionCount + nativeCount > TRACE_MERGE_MAX_HEADER_COUNT ||
                mergedBytes + injectionBytes + nativeBytes > TRACE_MERGE_MAX_HEADER_BYTES
            ) {
                return options;
            }
        }
        if (arrayIsArray(existing)) {
            for (let ti = 0; ti < traceNames.length; ti += 1) {
                const name = traceNames[ti];
                if (callerHasTrace(name)) continue;
                defineOwn(merged, merged.length, [name, traceHeaders[name]], true, true);
            }
        } else {
            for (let ti = 0; ti < traceNames.length; ti += 1) {
                const name = traceNames[ti];
                if (callerHasTrace(name)) continue;
                defineOwn(merged, name, traceHeaders[name], true, true);
            }
        }
        const out = {};
        for (let oi = 0; oi < optionKeys.length; oi += 1) {
            const key = optionKeys[oi];
            if (key === "headers") continue;
            defineOwn(out, key, getOwnPropertyDescriptor(options, key).value, true, true);
        }
        defineOwn(out, "headers", merged, true, true);
        return out;
    }

    function tracedFetchSync(url, options) {
        const handler = fetchInstrumentationSlot && fetchInstrumentationSlot.handler;
        if (!handler) return fetchSync(url, options);
        let ticket = null;
        try {
            ticket = handler.begin(url, ownDataOption(options, "method"));
        } catch {
            ticket = null;
        }
        if (!ticket) return fetchSync(url, options);
        const outgoing = ticket.headers ? withTraceHeaders(options, ticket.headers) : options;
        let result;
        try {
            result = handler.run(ticket, () => fetchSync(url, outgoing));
        } catch (error) {
            handler.finish(ticket, true, error);
            throw error;
        }
        handler.finish(ticket, false);
        return result;
    }

    function tracedFetch(url, options) {
        const handler = fetchInstrumentationSlot && fetchInstrumentationSlot.handler;
        if (!handler) return fetch(url, options);
        let ticket = null;
        try {
            ticket = handler.begin(url, ownDataOption(options, "method"));
        } catch {
            ticket = null;
        }
        if (!ticket) return fetch(url, options);
        const outgoing = ticket.headers ? withTraceHeaders(options, ticket.headers) : options;
        const promise = handler.run(ticket, () => fetch(url, outgoing));
        return promise.then(
            (value) => {
                handler.finish(ticket, false);
                return value;
            },
            (error) => {
                handler.finish(ticket, true, error);
                throw error;
            },
        );
    }

    return freeze({
        FetchError,
        download,
        downloadSync,
        fetch: tracedFetch,
        fetchSync: tracedFetchSync,
    });
}
