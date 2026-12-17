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
    const getOwnPropertyNames = Object.getOwnPropertyNames;
    const getOwnPropertySymbols = Object.getOwnPropertySymbols;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectCreate = boot ? boot.objectCreate : Object.create;
    const callBind = boot ? null : Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = boot ? null : (fn) => callBind(Function.prototype.call, fn);
    const hasOwn = boot ? boot.hasOwn : fnCallBind(Object.prototype.hasOwnProperty);
    const jsonParse = boot ? boot.jsonParse : JSON.parse;
    const objectKeys = boot && boot.objectKeys ? boot.objectKeys : Object.keys;
    const getOwnDesc = boot && boot.objectGetOwnPropertyDescriptor ? boot.objectGetOwnPropertyDescriptor : Object.getOwnPropertyDescriptor;
    const arrayIsArray = boot && boot.arrayIsArray ? boot.arrayIsArray : Array.isArray;
    const stringToLowerCase = boot ? boot.strLower : fnCallBind(String.prototype.toLowerCase);

    const typedArrayProto = boot ? null : getPrototypeOf(makeUint8Array.prototype);
    const typedArraySet = boot ? boot.uint8Set : fnCallBind(typedArrayProto.set);
    const typedArrayByteLength = boot
        ? boot.taByteLength
        : fnCallBind(ownAccessorGet(getOwnPropertyDescriptor(typedArrayProto, "byteLength")));
    const typedArrayToStringTag = boot
        ? boot.taTag
        : fnCallBind(ownAccessorGet(getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag)));
    const typedArrayIndexOf = boot ? boot.taIndexOf : fnCallBind(typedArrayProto.indexOf);

    const makeWeakMap = boot ? boot.makeWeakMap : WeakMap;
    const weakMapGet = boot ? boot.weakMapGet : fnCallBind(makeWeakMap.prototype.get);
    const weakMapSet = boot ? boot.weakMapSet : fnCallBind(makeWeakMap.prototype.set);
    const PromiseCtor = boot ? boot.Promise : Promise;
    const promiseThen = boot ? boot.promiseThen : fnCallBind(PromiseCtor.prototype.then);

    const hostIsProxy = host.isProxy;
    const hostIsPlainObject = host.isPlainObject;

    // Native strict plain-object check (class identity), matching the
    // Lite native options parser exactly: exotic objects are rejected
    // even if their prototype was reset to `Object.prototype` or `null`.
    function isPlainOptionObject(value) {
        if (typeof hostIsPlainObject === "function") {
            return !!hostIsPlainObject(value);
        }
        if (!value || typeof value !== "object") return false;
        const proto = getPrototypeOf(value);
        return proto === Object.prototype || proto === null;
    }

    function isNativeProxy(value) {
        return typeof hostIsProxy === "function"
            && value !== null
            && (typeof value === "object" || typeof value === "function")
            ? !!hostIsProxy(value)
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

    const hostFetchSync = host.fetchSync;
    const hostFetchStart = host.fetchStart;
    const hostDownloadSync = host.downloadSync;
    const hostDownloadStart = host.downloadStart;
    const hostCancelOp = host.cancelOp;
    const hostDecodeUtf8Strict = host.decodeUtf8Strict;

    const responseBytes = new makeWeakMap();
    const responseHeaders = new makeWeakMap();
    const responseRawHeaders = new makeWeakMap();
    const responseText = new makeWeakMap();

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
            // Pristine bootstrap state first: a guest-shadowed
            // `signal.reason` own property must never replace the
            // real abort reason of a native AbortSignal.
            if (signal !== undefined && signal !== null
                && typeof host.signalState === "function") {
                const state = host.signalState(signal);
                // Non-null pristine state is authoritative even when
                // `state.reason` is `undefined` (e.g. `AbortSignal.any()`):
                // never fall back to the shadowable public `signal.reason`.
                if (state && typeof state === "object") {
                    return state.reason;
                }
            }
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
            const cached = weakMapGet(responseText, this);
            if (cached !== undefined) return cached;
            const raw = weakMapGet(responseBytes, this);
            if (raw === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            const headers = weakMapGet(responseHeaders, this);
            const contentType = headers && hasOwn(headers, "content-type") ? headers["content-type"] : undefined;
            const res = hostDecodeUtf8Strict(raw, contentType);
            if (!res.ok) {
                throw makeFetchError(res);
            }
            weakMapSet(responseText, this, res.text);
            return res.text;
        }

        json() {
            const raw = weakMapGet(responseBytes, this);
            if (raw === undefined) {
                throw new makeTypeError("invalid FetchResponse receiver");
            }
            const decoded = { ok: true, text: this.text() };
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
        let unsubscribeAbort = undefined;
        const cleanupRegisteredAbortListener = () => {
            if (typeof unsubscribeAbort === "function") {
                unsubscribeAbort();
                unsubscribeAbort = undefined;
            } else {
                cleanupAbortListener(signal, onAbort);
            }
        };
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
                                cleanupRegisteredAbortListener();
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
                            cleanupRegisteredAbortListener();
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
            // Genuine `AbortSignal` (pristine state non-null):
            // subscribe through the bootstrap-captured pristine
            // `signalSubscribe` so shadowed `aborted`/`reason`/
            // `addEventListener` cannot suppress cancellation, and
            // keep its returned unsubscribe for cleanup. Fake
            // signal-like objects (state `null`) keep the legacy
            // mutable `addEventListener` path and its errors.
            const pristineState = typeof host.signalState === "function"
                ? host.signalState(signal)
                : undefined;
            if (pristineState !== null && pristineState !== undefined
                && typeof host.signalSubscribe === "function") {
                unsubscribeAbort = host.signalSubscribe(signal, onAbort);
            } else if (typeof host.signalSubscribe !== "function"
                && typeof host.signalState === "function" && pristineState === null) {
                throw new makeTypeError("options.signal must be an AbortSignal");
            } else {
                signal.addEventListener("abort", onAbort, { once: true });
            }
        } catch (regErr) {
            try {
                if (listenerAttempted) {
                    cleanupRegisteredAbortListener();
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


    // Private `vael:fetch` auto-instrumentation hook, wired at bootstrap
    // through `host.fetchInstrumentation` (the same slot object handed to
    // `vael:trace`). No writable global is consulted and execution control
    // never leaves this wrapper: the handler only creates/finishes spans,
    // reports whether an allowlisted origin may receive a traceparent, and
    // runs the real fetch inside the child span context.
    const fetchInstrumentationSlot = host.fetchInstrumentation || null;

    function ownDataOption(options, key) {
        if (!options || typeof options !== "object" || isNativeProxy(options)) return undefined;
        return ownDataValue(getOwnDesc(options, key));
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
        const desc = getOwnDesc(options, key);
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
                const desc = getOwnDesc(existing, i);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set")) return false;
                const pair = desc.value;
                if (isNativeProxy(pair) || !arrayIsArray(pair) || pair.length !== 2) return false;
                if (getOwnPropertySymbols(pair).length !== 0) return false;
                for (let j = 0; j < 2; j += 1) {
                    const pairDesc = getOwnDesc(pair, j);
                    if (pairDesc === undefined || !(hasOwn(pairDesc, "value")) || hasOwn(pairDesc, "get") || hasOwn(pairDesc, "set")) return false;
                }
                if (typeof pair[0] !== "string" || typeof pair[1] !== "string") return false;
                total += utf8UpperBoundBytes(pair[0]) + utf8UpperBoundBytes(pair[1]);
                if (total > TRACE_MERGE_MAX_HEADER_BYTES) return true;
            }
            return false;
        }
        if (existing !== null && typeof existing === "object") {
            if (!isPlainOptionObject(existing)) return false;
            const keys = getOwnPropertyNames(existing);
            if (keys.length > TRACE_MERGE_MAX_HEADER_COUNT) return true;
            let total = 0;
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                const desc = getOwnDesc(existing, key);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set") || desc.enumerable !== true) return false;
                if (typeof desc.value !== "string") return false;
                total += utf8UpperBoundBytes(key) + utf8UpperBoundBytes(desc.value);
                if (total > TRACE_MERGE_MAX_HEADER_BYTES) return true;
            }
            return false;
        }
        return false;
    }

    function withTraceHeaders(options, traceHeaders) {
        const traceNames = objectKeys(traceHeaders);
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
            const freshOptions = objectCreate(null);
            defineOwn(freshOptions, "headers", mergedFresh, true, true);
            return freshOptions;
        }
        if (!options || typeof options !== "object" || isNativeProxy(options)) return options;
        if (!isPlainOptionObject(options)) return options;
        if (getOwnPropertySymbols(options).length !== 0) return options;
        const optionKeys = getOwnPropertyNames(options);
        for (let oi = 0; oi < optionKeys.length; oi += 1) {
            const key = optionKeys[oi];
            const desc = getOwnDesc(options, key);
            if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set") || desc.enumerable !== true) return options;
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
        const headersDesc = getOwnDesc(options, "headers");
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
                const desc = getOwnDesc(existing, i);
                if (desc === undefined || !(hasOwn(desc, "value")) || hasOwn(desc, "get") || hasOwn(desc, "set")) return options;
                const pair = desc.value;
                if (isNativeProxy(pair) || !arrayIsArray(pair) || pair.length !== 2) return options;
                if (getOwnPropertySymbols(pair).length !== 0) return options;
                for (let j = 0; j < 2; j += 1) {
                    const pairDesc = getOwnDesc(pair, j);
                    if (pairDesc === undefined || !(hasOwn(pairDesc, "value")) || hasOwn(pairDesc, "get") || hasOwn(pairDesc, "set")) return options;
                }
                if (typeof pair[0] !== "string" || typeof pair[1] !== "string") return options;
                noteCallerTrace(pair[0]);
                defineOwn(merged, merged.length, [pair[0], pair[1]], true, true);
            }
        } else if (typeof existing === "object") {
            if (!isPlainOptionObject(existing)) return options;
            if (getOwnPropertySymbols(existing).length !== 0) return options;
            merged = objectCreate(null);
            const existingKeys = getOwnPropertyNames(existing);
            for (let ei = 0; ei < existingKeys.length; ei += 1) {
                const key = existingKeys[ei];
                const desc = getOwnDesc(existing, key);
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
        // The native parser accepts null-prototype bags (own-property
        // enumeration), so the copied options need no prototype ceremony.
        const target = objectCreate(null);
        for (let oi = 0; oi < optionKeys.length; oi += 1) {
            const key = optionKeys[oi];
            if (key === "headers") continue;
            defineOwn(target, key, getOwnDesc(options, key).value, true, true);
        }
        defineOwn(target, "headers", merged, true, true);
        return target;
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
        return promiseThen(promise,
            (value) => {
                handler.finish(ticket, false);
                return value;
            },
            (error) => {
                handler.finish(ticket, true, error);
                throw error;
            });
    }

    const mod = objectCreate(null);
    defineOwn(mod, "FetchError", FetchError, true, false);
    defineOwn(mod, "download", download, true, false);
    defineOwn(mod, "downloadSync", downloadSync, true, false);
    defineOwn(mod, "fetch", tracedFetch, true, false);
    defineOwn(mod, "fetchSync", tracedFetchSync, true, false);
    return freeze(mod);
}
