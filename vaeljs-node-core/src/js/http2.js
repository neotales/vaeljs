    // -------------------------------------------------------------------------
    // node:http2 (optional V8 `h2` and native Lite `simoom-h2` transport)
    // -------------------------------------------------------------------------
    let http2Mod = null;

    if (typeof host.netTcpConnect === "function" && netMod != null && tlsMod != null
        && (host.hasHttp2Surface === true || typeof host.http2Connect === "function")) {
        const H2_MAX_HEADER_BYTES = 64 * 1024;
        const H2_MAX_HEADERS = 256;
        const H2_MAX_WRITE_CHUNK = 16 * 1024 * 1024;
        // Upper bound on raw string code units accepted for encoding. Hex needs
        // two characters per byte, so nothing at or below the 16 MiB byte limit
        // can exceed this; anything larger is rejected before scanning.
        const H2_MAX_ENCODING_INPUT_CHARS = H2_MAX_WRITE_CHUNK * 2;
        const H2_MAX_PACKED_SETTINGS_BYTES = 4096;
        const H2_HEADER_NAME_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
        const H2_HEADER_VALUE_INVALID_RE = /[\u0000-\u0008\u000a-\u001f\u007f]/;
        const H2_FORBIDDEN_HEADERS = new makeSet([
            "connection",
            "keep-alive",
            "proxy-connection",
            "transfer-encoding",
            "upgrade",
        ]);
        const H2_SENSITIVE_HEADERS = Symbol("sensitiveHeaders");
        const ZERO_PING_PAYLOAD = new Uint8Array(8);

        // Private routing state. Session/stream ids, header snapshots and ref
        // state live here rather than in writable own properties, so same-isolate
        // code cannot retarget another object's native operations by editing them.
        const h2SessionStates = new makeWeakMap();
        const h2StreamStates = new makeWeakMap();
        // Capture the intrinsics themselves and invoke them through
        // `Reflect.apply`, so a guest mutating `WeakMap.prototype` or
        // `Set.prototype` cannot hijack our routing bookkeeping.
        const reflectApply = Reflect.apply;
        const _bp = typeof bootProtos === "object" ? bootProtos : null;
        const wmGetFn = _bp ? _bp.weakMapGet : WeakMap.prototype.get;
        const wmSetFn = _bp ? _bp.weakMapSet : WeakMap.prototype.set;
        const wmHasFn = _bp ? _bp.weakMapHas : WeakMap.prototype.has;
        const wmDeleteFn = _bp ? _bp.weakMapDelete : WeakMap.prototype.delete;
        const setAddFn = _bp ? _bp.setAdd : Set.prototype.add;
        const setDeleteFn = _bp ? _bp.setDelete : Set.prototype.delete;
        const setHasFn = _bp ? _bp.setHas : Set.prototype.has;
        const setValuesFn = _bp ? _bp.setValues : Set.prototype.values;
        // Native promise continuations must not go through writable
        // `Promise.prototype` methods: a guest that replaces `.then` could
        // otherwise run its own handler instead of the one that installs a
        // native session/stream handle id.
        const promiseThen = _bp ? _bp.promiseThen : Promise.prototype.then;
        const regExpTest = _bp && typeof _bp.regExpTest === "function"
            ? _bp.regExpTest
            : fnCallBind(RegExp.prototype.test);
        // Boot-captured `Date.now` (`bootProtos.dateNow`): deadlines in
        // this module never read mutable `Date.now()` (Sec L1).
        const dateNow = _bp && typeof _bp.dateNow === "function"
            ? _bp.dateNow
            : Date.now;

        function wmGet(map, key) {
            return reflectApply(wmGetFn, map, [key]);
        }

        function wmSet(map, key, value) {
            return reflectApply(wmSetFn, map, [key, value]);
        }

        function wmHas(map, key) {
            return reflectApply(wmHasFn, map, [key]);
        }

        function wmDelete(map, key) {
            return reflectApply(wmDeleteFn, map, [key]);
        }

        function setAdd(set, value) {
            reflectApply(setAddFn, set, [value]);
            return set;
        }

        function setDelete(set, value) {
            return reflectApply(setDeleteFn, set, [value]);
        }

        function setHas(set, value) {
            return reflectApply(setHasFn, set, [value]);
        }

        function setValues(set) {
            return reflectApply(setValuesFn, set, []);
        }

        // Sec L1: boot-captured Set size/clear and Map iteration, so a
        // guest replacing `Set.prototype.{size,clear}` or
        // `Map.prototype.{keys,values}` (or the live map/set iterator
        // `%IteratorPrototype%.next`) cannot corrupt teardown or server
        // socket bookkeeping. `dateNow` is the boot-captured `Date.now`
        // from deps/eager scope; this module never reads mutable
        // `dateNow()` directly.
        const setClearFn = _bp && typeof _bp.setClearIntrinsic === "function"
            ? _bp.setClearIntrinsic
            : null;
        const setSizeGetFn = _bp && typeof _bp.setSizeGet === "function"
            ? _bp.setSizeGet
            : null;

        function setClear(set) {
            // `setClearIntrinsic` is a boot-bound function: the receiver
            // is its first explicit argument.
            if (setClearFn !== null) setClearFn(set);
            else set.clear();
        }

        function setSize(set) {
            return setSizeGetFn !== null ? setSizeGetFn(set) : set.size;
        }

        const mapKeysFn = _bp && typeof _bp.mapKeysIntrinsic === "function"
            ? _bp.mapKeysIntrinsic
            : null;
        const mapValuesFn = _bp && typeof _bp.mapValuesIntrinsic === "function"
            ? _bp.mapValuesIntrinsic
            : null;
        const mapIterNextFn = _bp && typeof _bp.mapIterProtoNext === "function"
            ? _bp.mapIterProtoNext
            : null;

        function bootMapIterList(map, intrinsicFn) {
            const out = [];
            if (intrinsicFn === null || mapIterNextFn === null) return out;
            // Boot-bound intrinsic: receiver is the first explicit argument.
            const iter = intrinsicFn(map);
            for (;;) {
                const step = mapIterNextFn(iter);
                if (step.done) break;
                defineDataProp(out, out.length, step.value);
            }
            return out;
        }

        function bootMapKeyList(map) {
            return bootMapIterList(map, mapKeysFn);
        }

        function bootMapValueList(map) {
            return bootMapIterList(map, mapValuesFn);
        }

        // NH2-09: boot-captured array intrinsics and Set-iterator advance, so
        // a guest replacing `Array.prototype.push`/`filter` (or the live
        // `%SetIteratorPrototype%` next) cannot inject, drop, reorder, or
        // duplicate the header pairs and sensitive-name list we send.
        // Internal appends go through `defineDataProp(arr, arr.length, v)`
        // (Sec L1) so an `Array.prototype["0"]` setter can never intercept
        // a wire/internal array push.
        const arrayFilterFn = _bp && typeof _bp.arrayFilterIntrinsic === "function"
            ? _bp.arrayFilterIntrinsic
            : fnCallBind(Array.prototype.filter);
        const setIterNextFn = _bp && typeof _bp.setIterProtoNext === "function"
            ? _bp.setIterProtoNext
            : null;

        function setValueList(set) {
            const iter = setValues(set);
            const out = [];
            if (setIterNextFn !== null) {
                for (;;) {
                    const step = setIterNextFn(iter);
                    if (step.done) break;
                    defineDataProp(out, out.length, step.value);
                }
            } else {
                for (;;) {
                    const step = iter.next();
                    if (step.done) break;
                    defineDataProp(out, out.length, step.value);
                }
            }
            return out;
        }

        function forEachSetValue(set, fn) {
            const list = setValueList(set);
            for (let i = 0; i < list.length; i++) fn(list[i]);
        }

        function applyIntrinsic(fn, receiver, args) {
            return reflectApply(fn, receiver, args);
        }

        // Attaches a continuation through the captured intrinsic `then`, so a
        // guest tampering with `Promise.prototype.then` cannot intercept it.
        function thenIntrinsic(promise, onFulfilled, onRejected) {
            return applyIntrinsic(promiseThen, promise, [onFulfilled, onRejected]);
        }

        function awaitIntrinsic(promise) {
            return thenIntrinsic(promise, (value) => value, (error) => {
                throw error;
            });
        }

        function ignoreRejection(promise) {
            thenIntrinsic(promise, undefined, () => {});
            return promise;
        }

        // Intrinsic `Promise.prototype.then` still derives its result through the
        // receiver's species constructor, so that derived promise (and its
        // payload) must never be trusted for routing. Keep a genuine `Promise`
        // for wrapping when a real promise is needed internally, and an
        // untampered integer check for native id validation.
        const NativePromise = _bp ? _bp.NativePromise : Promise;
        const numberIsInteger = Number.isInteger;
        const numberIsSafeInteger = bootNumberIsSafeInteger;

        // A native reservation id is a positive safe integer. Validate it from
        // the raw completion payload before it is ever used to commit or cancel,
        // so a substituted fulfillment cannot free another stream's reservation.
        function isPositiveSafeInteger(value) {
            return numberIsSafeInteger(value) && value > 0;
        }

        // Registers a private continuation on a raw native op promise. Only the
        // handler arguments (the native payload) are used; the derived promise
        // the intrinsic creates is discarded for routing and merely silenced so
        // a throwing listener cannot surface as an unhandled rejection.
        function continueNative(promise, onFulfilled, onRejected) {
            const derived = thenIntrinsic(promise, onFulfilled, onRejected);
            try {
                ignoreRejection(derived);
            } catch {}
            return derived;
        }

        function h2SessionStateOf(value) {
            const state = wmGet(h2SessionStates, value);
            if (state === undefined) {
                throw h2Error("ERR_INVALID_ARG_TYPE", "Expected an Http2Session", makeTypeError);
            }
            return state;
        }

        function h2StreamStateOf(value) {
            const state = wmGet(h2StreamStates, value);
            if (state === undefined) {
                throw h2Error("ERR_INVALID_ARG_TYPE", "Expected an Http2Stream", makeTypeError);
            }
            return state;
        }

        function h2Error(code, message, Ctor) {
            return makeNodeError(Ctor || makeError, code, message);
        }

        function h2DestroyedError() {
            return h2Error("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed");
        }

        // Module-private: never exposed as a method, so same-isolate code cannot
        // inject an arbitrary native op/stream id into another object's routing.
        function trackSessionOp(session, promise) {
            const state = h2SessionStateOf(session);
            setAdd(state.pending, promise);
            if (!state.ref) unrefOpPromise(promise);
            const drop = () => setDelete(state.pending, promise);
            thenIntrinsic(promise, drop, drop);
            return promise;
        }

        // Settles every waiter registered while the session id was unknown. Each
        // waiter reads the id from private state; only the readiness signal and
        // a connect error cross this boundary.
        function settleConnectWaiters(state, error) {
            const waiters = state.connectWaiters;
            state.connectWaiters = [];
            if (error) {
                state.connectError = error;
                for (let i = 0; i < waiters.length; i++) {
                    try {
                        waiters[i][1](error);
                    } catch {}
                }
                return;
            }
            for (let i = 0; i < waiters.length; i++) {
                try {
                    waiters[i][0]();
                } catch (error) {
                    try {
                        waiters[i][1](error);
                    } catch {}
                }
            }
        }

        // Resolves once the native connect stored its id in private state. The
        // fulfillment value is intentionally `undefined`; callers read the id
        // from `h2SessionStateOf(session).id` themselves.
        function whenConnected(session) {
            const state = h2SessionStateOf(session);
            if (state.id !== 0) {
                return new NativePromise((resolve) => {
                    resolve();
                });
            }
            const known = state.connectError;
            if (known !== null) {
                return new NativePromise((_resolve, reject) => {
                    reject(known);
                });
            }
            return new NativePromise((resolve, reject) => {
                defineDataProp(state.connectWaiters, state.connectWaiters.length, [resolve, reject]);
            });
        }

        function setSessionRef(session, refed) {
            const state = h2SessionStateOf(session);
            state.ref = Boolean(refed);
            if (state.id !== 0) {
                if (typeof host.http2SessionSetRef === "function") {
                    if (state.ref) host.http2SessionSetRef(state.id);
                    else host.http2SessionSetUnref(state.id);
                }
            }
            forEachSetValue(state.pending, (promise) => {
                if (state.ref) refOpPromise(promise);
                else unrefOpPromise(promise);
            });
            if (session._timeoutTimer !== null) {
                if (state.ref) session._timeoutTimer.ref();
                else session._timeoutTimer.unref();
            }
            forEachSetValue(state.streams, (stream) => {
                if (stream._timeoutTimer !== null) {
                    if (state.ref) stream._timeoutTimer.ref();
                    else stream._timeoutTimer.unref();
                }
            });
        }

        // ----- constants -----------------------------------------------------
        const h2Constants = objectCreate(null);

        const H2_HEADER_SUFFIXES = [
            "STATUS", "METHOD", "AUTHORITY", "SCHEME", "PATH", "PROTOCOL",
            "ACCEPT_ENCODING", "ACCEPT_LANGUAGE", "ACCEPT_RANGES", "ACCEPT",
            "ACCESS_CONTROL_ALLOW_CREDENTIALS", "ACCESS_CONTROL_ALLOW_HEADERS",
            "ACCESS_CONTROL_ALLOW_METHODS", "ACCESS_CONTROL_ALLOW_ORIGIN",
            "ACCESS_CONTROL_EXPOSE_HEADERS", "ACCESS_CONTROL_REQUEST_HEADERS",
            "ACCESS_CONTROL_REQUEST_METHOD", "AGE", "AUTHORIZATION", "CACHE_CONTROL",
            "CONNECTION", "CONTENT_DISPOSITION", "CONTENT_ENCODING", "CONTENT_LENGTH",
            "CONTENT_TYPE", "COOKIE", "DATE", "ETAG", "FORWARDED", "HOST",
            "IF_MODIFIED_SINCE", "IF_NONE_MATCH", "IF_RANGE", "LAST_MODIFIED",
            "LINK", "LOCATION", "RANGE", "REFERER", "SERVER", "SET_COOKIE",
            "STRICT_TRANSPORT_SECURITY", "TRANSFER_ENCODING", "TE",
            "UPGRADE_INSECURE_REQUESTS", "UPGRADE", "USER_AGENT", "VARY",
            "X_CONTENT_TYPE_OPTIONS", "X_FRAME_OPTIONS", "KEEP_ALIVE",
            "PROXY_CONNECTION", "X_XSS_PROTECTION", "ALT_SVC",
            "CONTENT_SECURITY_POLICY", "EARLY_DATA", "EXPECT_CT", "ORIGIN",
            "PURPOSE", "TIMING_ALLOW_ORIGIN", "X_FORWARDED_FOR", "PRIORITY",
            "ACCEPT_CHARSET", "ACCESS_CONTROL_MAX_AGE", "ALLOW",
            "CONTENT_LANGUAGE", "CONTENT_LOCATION", "CONTENT_MD5", "CONTENT_RANGE",
            "DNT", "EXPECT", "EXPIRES", "FROM", "IF_MATCH", "IF_UNMODIFIED_SINCE",
            "MAX_FORWARDS", "PREFER", "PROXY_AUTHENTICATE", "PROXY_AUTHORIZATION",
            "REFRESH", "RETRY_AFTER", "TRAILER", "TK", "VIA", "WARNING",
            "WWW_AUTHENTICATE", "HTTP2_SETTINGS",
        ];
        const H2_PSEUDO_HEADERS = {
            STATUS: ":status",
            METHOD: ":method",
            AUTHORITY: ":authority",
            SCHEME: ":scheme",
            PATH: ":path",
            PROTOCOL: ":protocol",
        };
        for (let i = 0; i < H2_HEADER_SUFFIXES.length; i++) {
            const suffix = H2_HEADER_SUFFIXES[i];
            h2Constants["HTTP2_HEADER_" + suffix] = H2_PSEUDO_HEADERS[suffix] ??
                suffix.toLowerCase().replace(/_/g, "-");
        }

        const H2_METHOD_SUFFIXES = [
            "ACL", "BASELINE_CONTROL", "BIND", "CHECKIN", "CHECKOUT", "CONNECT",
            "COPY", "DELETE", "GET", "HEAD", "LABEL", "LINK", "LOCK", "MERGE",
            "MKACTIVITY", "MKCALENDAR", "MKCOL", "MKREDIRECTREF", "MKWORKSPACE",
            "MOVE", "OPTIONS", "ORDERPATCH", "PATCH", "POST", "PRI", "PROPFIND",
            "PROPPATCH", "PUT", "REBIND", "REPORT", "SEARCH", "TRACE", "UNBIND",
            "UNCHECKOUT", "UNLINK", "UNLOCK", "UPDATE", "UPDATEREDIRECTREF",
            "VERSION_CONTROL",
        ];
        for (let i = 0; i < H2_METHOD_SUFFIXES.length; i++) {
            const suffix = H2_METHOD_SUFFIXES[i];
            h2Constants["HTTP2_METHOD_" + suffix] = suffix.replace(/_/g, "-");
        }

        const H2_STATUS_VALUES = [
            ["CONTINUE", 100], ["SWITCHING_PROTOCOLS", 101], ["PROCESSING", 102],
            ["EARLY_HINTS", 103], ["OK", 200], ["CREATED", 201], ["ACCEPTED", 202],
            ["NON_AUTHORITATIVE_INFORMATION", 203], ["NO_CONTENT", 204],
            ["RESET_CONTENT", 205], ["PARTIAL_CONTENT", 206], ["MULTI_STATUS", 207],
            ["ALREADY_REPORTED", 208], ["IM_USED", 226], ["MULTIPLE_CHOICES", 300],
            ["MOVED_PERMANENTLY", 301], ["FOUND", 302], ["SEE_OTHER", 303],
            ["NOT_MODIFIED", 304], ["USE_PROXY", 305], ["TEMPORARY_REDIRECT", 307],
            ["PERMANENT_REDIRECT", 308], ["BAD_REQUEST", 400], ["UNAUTHORIZED", 401],
            ["PAYMENT_REQUIRED", 402], ["FORBIDDEN", 403], ["NOT_FOUND", 404],
            ["METHOD_NOT_ALLOWED", 405], ["NOT_ACCEPTABLE", 406],
            ["PROXY_AUTHENTICATION_REQUIRED", 407], ["REQUEST_TIMEOUT", 408],
            ["CONFLICT", 409], ["GONE", 410], ["LENGTH_REQUIRED", 411],
            ["PRECONDITION_FAILED", 412], ["PAYLOAD_TOO_LARGE", 413],
            ["URI_TOO_LONG", 414], ["UNSUPPORTED_MEDIA_TYPE", 415],
            ["RANGE_NOT_SATISFIABLE", 416], ["EXPECTATION_FAILED", 417],
            ["TEAPOT", 418], ["MISDIRECTED_REQUEST", 421],
            ["UNPROCESSABLE_ENTITY", 422], ["LOCKED", 423],
            ["FAILED_DEPENDENCY", 424], ["TOO_EARLY", 425],
            ["UPGRADE_REQUIRED", 426], ["PRECONDITION_REQUIRED", 428],
            ["TOO_MANY_REQUESTS", 429], ["REQUEST_HEADER_FIELDS_TOO_LARGE", 431],
            ["UNAVAILABLE_FOR_LEGAL_REASONS", 451], ["INTERNAL_SERVER_ERROR", 500],
            ["NOT_IMPLEMENTED", 501], ["BAD_GATEWAY", 502],
            ["SERVICE_UNAVAILABLE", 503], ["GATEWAY_TIMEOUT", 504],
            ["HTTP_VERSION_NOT_SUPPORTED", 505], ["VARIANT_ALSO_NEGOTIATES", 506],
            ["INSUFFICIENT_STORAGE", 507], ["LOOP_DETECTED", 508],
            ["BANDWIDTH_LIMIT_EXCEEDED", 509], ["NOT_EXTENDED", 510],
            ["NETWORK_AUTHENTICATION_REQUIRED", 511],
        ];
        for (let i = 0; i < H2_STATUS_VALUES.length; i++) {
            h2Constants["HTTP_STATUS_" + H2_STATUS_VALUES[i][0]] = H2_STATUS_VALUES[i][1];
        }

        const H2_NUMERIC_CONSTANTS = {
            NGHTTP2_ERR_FRAME_SIZE_ERROR: -522,
            NGHTTP2_SESSION_SERVER: 0,
            NGHTTP2_SESSION_CLIENT: 1,
            NGHTTP2_STREAM_STATE_IDLE: 1,
            NGHTTP2_STREAM_STATE_OPEN: 2,
            NGHTTP2_STREAM_STATE_RESERVED_LOCAL: 3,
            NGHTTP2_STREAM_STATE_RESERVED_REMOTE: 4,
            NGHTTP2_STREAM_STATE_HALF_CLOSED_LOCAL: 5,
            NGHTTP2_STREAM_STATE_HALF_CLOSED_REMOTE: 6,
            NGHTTP2_STREAM_STATE_CLOSED: 7,
            NGHTTP2_FLAG_NONE: 0,
            NGHTTP2_FLAG_END_STREAM: 1,
            NGHTTP2_FLAG_END_HEADERS: 4,
            NGHTTP2_FLAG_ACK: 1,
            NGHTTP2_FLAG_PADDED: 8,
            NGHTTP2_FLAG_PRIORITY: 32,
            NGHTTP2_SETTINGS_HEADER_TABLE_SIZE: 1,
            NGHTTP2_SETTINGS_ENABLE_PUSH: 2,
            NGHTTP2_SETTINGS_MAX_CONCURRENT_STREAMS: 3,
            NGHTTP2_SETTINGS_INITIAL_WINDOW_SIZE: 4,
            NGHTTP2_SETTINGS_MAX_FRAME_SIZE: 5,
            NGHTTP2_SETTINGS_MAX_HEADER_LIST_SIZE: 6,
            NGHTTP2_SETTINGS_ENABLE_CONNECT_PROTOCOL: 8,
            NGHTTP2_NO_ERROR: 0,
            NGHTTP2_PROTOCOL_ERROR: 1,
            NGHTTP2_INTERNAL_ERROR: 2,
            NGHTTP2_FLOW_CONTROL_ERROR: 3,
            NGHTTP2_SETTINGS_TIMEOUT: 4,
            NGHTTP2_STREAM_CLOSED: 5,
            NGHTTP2_FRAME_SIZE_ERROR: 6,
            NGHTTP2_REFUSED_STREAM: 7,
            NGHTTP2_CANCEL: 8,
            NGHTTP2_COMPRESSION_ERROR: 9,
            NGHTTP2_CONNECT_ERROR: 10,
            NGHTTP2_ENHANCE_YOUR_CALM: 11,
            NGHTTP2_INADEQUATE_SECURITY: 12,
            NGHTTP2_HTTP_1_1_REQUIRED: 13,
            NGHTTP2_DEFAULT_WEIGHT: 16,
            DEFAULT_SETTINGS_HEADER_TABLE_SIZE: 4096,
            DEFAULT_SETTINGS_ENABLE_PUSH: 1,
            DEFAULT_SETTINGS_MAX_CONCURRENT_STREAMS: 4294967295,
            DEFAULT_SETTINGS_INITIAL_WINDOW_SIZE: 65535,
            DEFAULT_SETTINGS_MAX_FRAME_SIZE: 16384,
            DEFAULT_SETTINGS_MAX_HEADER_LIST_SIZE: 65535,
            DEFAULT_SETTINGS_ENABLE_CONNECT_PROTOCOL: 0,
            MAX_MAX_FRAME_SIZE: 16777215,
            MAX_INITIAL_WINDOW_SIZE: 2147483647,
            MIN_MAX_FRAME_SIZE: 16384,
            PADDING_STRATEGY_NONE: 0,
            PADDING_STRATEGY_ALIGNED: 1,
            PADDING_STRATEGY_MAX: 2,
            PADDING_STRATEGY_CALLBACK: 1,
        };
        const h2NumericKeys = objectKeys(H2_NUMERIC_CONSTANTS);
        for (let i = 0; i < h2NumericKeys.length; i++) {
            const key = h2NumericKeys[i];
            h2Constants[key] = H2_NUMERIC_CONSTANTS[key];
        }
        Object.freeze(h2Constants);

        // ----- settings ------------------------------------------------------
        function getDefaultSettings() {
            const out = objectCreate(null);
            defineDataProp(out, "headerTableSize", 4096);
            defineDataProp(out, "enablePush", true);
            defineDataProp(out, "initialWindowSize", 65535);
            defineDataProp(out, "maxFrameSize", 16384);
            defineDataProp(out, "maxConcurrentStreams", 4294967295);
            defineDataProp(out, "maxHeaderSize", 65535);
            defineDataProp(out, "maxHeaderListSize", 65535);
            defineDataProp(out, "enableConnectProtocol", false);
            return out;
        }

        function copyNullProto(source) {
            const out = objectCreate(null);
            for (const name of objectKeys(source)) defineDataProp(out, name, source[name]);
            return out;
        }

        function flattenHeaderPairs(pairs) {
            const out = [];
            let index = 0;
            for (let i = 0; i < pairs.length; i++) {
                out[index++] = pairs[i][0];
                out[index++] = pairs[i][1];
            }
            return out;
        }

        const H2_SETTING_FIELDS = [
            ["headerTableSize", 1, 0, 4294967295, false],
            ["enablePush", 2, 0, 1, true],
            ["maxConcurrentStreams", 3, 0, 4294967295, false],
            ["initialWindowSize", 4, 0, 2147483647, false],
            ["maxFrameSize", 5, 16384, 16777215, false],
            ["maxHeaderListSize", 6, 0, 4294967295, false],
            ["enableConnectProtocol", 8, 0, 1, true],
        ];

        function settingNumber(name, value, min, max, isBool) {
            if (isBool) {
                if (value === true) return 1;
                if (value === false) return 0;
                if (value === 1 || value === 0) return value;
                throw h2Error(
                    "ERR_HTTP2_INVALID_SETTING_VALUE",
                    `Invalid value for setting "${name}": ${String(value)}`,
                    makeRangeError,
                );
            }
            const num = Number(value);
            if (!numberIsInteger(num) || num < min || num > max) {
                throw h2Error(
                    "ERR_HTTP2_INVALID_SETTING_VALUE",
                    `Invalid value for setting "${name}": ${String(value)}`,
                    makeRangeError,
                );
            }
            return num;
        }

        function getPackedSettings(settings) {
            const opts = settings && typeof settings === "object" ? settings : {};
            const records = [];
            for (let i = 0; i < H2_SETTING_FIELDS.length; i++) {
                const field = H2_SETTING_FIELDS[i];
                const name = field[0];
                if (!hasOwn(opts, name) || opts[name] === undefined) continue;
                defineDataProp(records, records.length, [field[1], settingNumber(name, opts[name], field[2], field[3], field[4])]);
            }
            const out = Buffer.alloc(records.length * 6);
            for (let i = 0; i < records.length; i++) {
                const id = records[i][0];
                const value = records[i][1];
                out[i * 6] = (id >>> 8) & 0xff;
                out[i * 6 + 1] = id & 0xff;
                out[i * 6 + 2] = (value >>> 24) & 0xff;
                out[i * 6 + 3] = (value >>> 16) & 0xff;
                out[i * 6 + 4] = (value >>> 8) & 0xff;
                out[i * 6 + 5] = value & 0xff;
            }
            return out;
        }

        function getUnpackedSettings(buffer) {
            const view = readViewSlice(buffer);
            if (view === null) {
                throw h2Error(
                    "ERR_INVALID_ARG_TYPE",
                    "The \"buffer\" argument must be a Buffer, TypedArray, or DataView",
                    makeTypeError,
                );
            }
            if (isSharedArrayBuffer(view.buffer)) {
                throw h2Error(
                    "ERR_INVALID_ARG_TYPE",
                    "The \"buffer\" argument must not be backed by a SharedArrayBuffer",
                    makeTypeError,
                );
            }
            if (view.length > H2_MAX_PACKED_SETTINGS_BYTES) {
                throw h2Error(
                    "ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH",
                    `Packed settings must not exceed ${H2_MAX_PACKED_SETTINGS_BYTES} bytes`,
                    makeRangeError,
                );
            }
            if (view.length % 6 !== 0) {
                throw h2Error(
                    "ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH",
                    "Packed settings length must be a multiple of six",
                    makeRangeError,
                );
            }
            const out = objectCreate(null);
            for (let offset = 0; offset < view.length; offset += 6) {
                const id = (view[offset] << 8) | view[offset + 1];
                const value = ((view[offset + 2] << 24) | (view[offset + 3] << 16) |
                    (view[offset + 4] << 8) | view[offset + 5]) >>> 0;
                for (let i = 0; i < H2_SETTING_FIELDS.length; i++) {
                    const field = H2_SETTING_FIELDS[i];
                    if (field[1] !== id) continue;
                    if (field[4]) {
                        if (value !== 0 && value !== 1) {
                            throw h2Error(
                                "ERR_HTTP2_INVALID_SETTING_VALUE",
                                `Invalid value for setting "${field[0]}": ${value}`,
                                makeRangeError,
                            );
                        }
                        defineDataProp(out, field[0], value !== 0);
                    } else {
                        if (value < field[2] || value > field[3]) {
                            throw h2Error(
                                "ERR_HTTP2_INVALID_SETTING_VALUE",
                                `Invalid value for setting "${field[0]}": ${value}`,
                                makeRangeError,
                            );
                        }
                        defineDataProp(out, field[0], value);
                    }
                }
            }
            return out;
        }

        // ----- header validation --------------------------------------------
        function validateH2HeaderName(name) {
            if (typeof name !== "string" || name.length === 0 || !regExpTest(H2_HEADER_NAME_RE, name)) {
                throw h2Error(
                    "ERR_INVALID_HTTP_TOKEN",
                    `Header name must be a valid HTTP token ["${String(name)}"]`,
                    makeTypeError,
                );
            }
        }

        function stringifyH2HeaderValue(name, value) {
            if (value === undefined) {
                throw h2Error(
                    "ERR_HTTP2_INVALID_HEADER_VALUE",
                    `Invalid value "undefined" for header "${name}"`,
                    makeTypeError,
                );
            }
            const text = String(value);
            if (regExpTest(H2_HEADER_VALUE_INVALID_RE, text)) {
                throw h2Error(
                    "ERR_INVALID_CHAR",
                    `Invalid character in header content ["${name}"]`,
                    makeTypeError,
                );
            }
            if (text.length > 0 &&
                (text.charCodeAt(0) === 32 || text.charCodeAt(0) === 9 ||
                    text.charCodeAt(text.length - 1) === 32 || text.charCodeAt(text.length - 1) === 9)) {
                throw h2Error(
                    "ERR_INVALID_CHAR",
                    `Header "${name}" must not begin or end with whitespace`,
                    makeTypeError,
                );
            }
            return text;
        }

        // Single append path for every outgoing header pair. The field count and
        // the cumulative byte budget are both checked before anything is pushed,
        // so pseudo-headers, singleton fields and multi-value array entries all
        // respect the same limit.
        function appendHeaderPair(collector, name, value) {
            if (collector.pairs.length >= H2_MAX_HEADERS) {
                throw h2Error(
                    "ERR_HTTP2_HEADER_LIST_SIZE",
                    "HTTP/2 request exceeds 256 header fields",
                );
            }
            collector.total += Buffer.byteLength(name, "utf8") + Buffer.byteLength(value, "utf8");
            if (collector.total > H2_MAX_HEADER_BYTES) {
                throw h2Error(
                    "ERR_HTTP2_HEADER_LIST_SIZE",
                    "HTTP/2 request headers exceed 64 KiB",
                );
            }
            defineDataProp(collector.pairs, collector.pairs.length, [name, value]);
        }

        function normalizeH2Headers(headers) {
            const input = headers === undefined || headers === null ? {} : headers;
            if (typeof input !== "object" || arrayIsArray(input)) {
                throw h2Error(
                    "ERR_INVALID_ARG_TYPE",
                    "The \"headers\" argument must be an object",
                    makeTypeError,
                );
            }
            let sensitive = [];
            const symbols = Object.getOwnPropertySymbols(input);
                for (let i = 0; i < symbols.length; i++) {
                if (symbols[i] !== H2_SENSITIVE_HEADERS) continue;
                const list = input[symbols[i]];
                if (!arrayIsArray(list)) {
                    throw h2Error(
                        "ERR_INVALID_ARG_TYPE",
                        "http2.sensitiveHeaders must be an array of header names",
                        makeTypeError,
                    );
                }
                sensitive = [];
                if (list.length > 256) {
                    throw h2Error("ERR_INVALID_ARG_VALUE", "Too many sensitive header names");
                }
                for (let j = 0; j < list.length; j++) {
                    if (typeof list[j] !== "string" || list[j].length === 0 || list[j].length > 256) {
                        throw h2Error(
                            "ERR_INVALID_ARG_TYPE",
                            "http2.sensitiveHeaders entries must be non-empty strings",
                            makeTypeError,
                        );
                    }
                    if (list[j][0] === ":") {
                        throw h2Error("ERR_INVALID_ARG_VALUE", "Pseudo-headers cannot be marked sensitive");
                    }
                    defineDataProp(sensitive, sensitive.length, list[j].toLowerCase());
                }
            }
            const collector = { pairs: [], total: 0 };
            const names = objectKeys(input);
            if (names.length > H2_MAX_HEADERS) {
                throw h2Error("ERR_HTTP2_HEADER_LIST_SIZE", "HTTP/2 request exceeds 256 header fields");
            }
            for (let i = 0; i < names.length; i++) {
                const name = names[i];
                const value = input[name];
                if (name.length > 0 && name.charCodeAt(0) === 58) {
                    if (name !== ":method" && name !== ":path" && name !== ":scheme" &&
                        name !== ":authority" && name !== ":protocol" && name !== ":status") {
                        throw h2Error(
                            "ERR_HTTP2_INVALID_PSEUDOHEADER",
                            `Invalid HTTP/2 pseudo-header: "${name}"`,
                            makeTypeError,
                        );
                    }
                    if (name === ":status") {
                        throw h2Error(
                            "ERR_HTTP2_INVALID_PSEUDOHEADER",
                            ":status is a response-only pseudo-header",
                            makeTypeError,
                        );
                    }
                    if (name === ":protocol" && typeof value !== "string") {
                        throw h2Error(
                            "ERR_HTTP2_HEADER_SINGLE_VALUE",
                            "Header field \":protocol\" must be a string",
                            makeTypeError,
                        );
                    }
                    if (arrayIsArray(value)) {
                        throw h2Error(
                            "ERR_HTTP2_HEADER_SINGLE_VALUE",
                            `Header field "${name}" must only have a single value`,
                            makeTypeError,
                        );
                    }
                    appendHeaderPair(collector, name, stringifyH2HeaderValue(name, value));
                    continue;
                }
                validateH2HeaderName(name);
                const lower = name.toLowerCase();
                if (setHas(H2_FORBIDDEN_HEADERS, lower)) {
                    throw h2Error(
                        "ERR_HTTP2_INVALID_CONNECTION_HEADERS",
                        `HTTP/1 Connection specific headers are forbidden: "${name}"`,
                        makeTypeError,
                    );
                }
                if (lower === "te") {
                    const values = arrayIsArray(value) ? value : [value];
                    for (let j = 0; j < values.length; j++) {
                        if (String(values[j]).toLowerCase() !== "trailers") {
                            throw h2Error(
                                "ERR_HTTP2_INVALID_CONNECTION_HEADERS",
                                `HTTP/1 Connection specific headers are forbidden: "${name}"`,
                                makeTypeError,
                            );
                        }
                    }
                    appendHeaderPair(collector, lower, stringifyH2HeaderValue(name, "trailers"));
                    continue;
                }
                if (lower === "content-length" || lower === "host") {
                    if (arrayIsArray(value)) {
                        throw h2Error(
                            "ERR_HTTP2_HEADER_SINGLE_VALUE",
                            `Header field "${name}" must only have a single value`,
                            makeTypeError,
                        );
                    }
                    const text = stringifyH2HeaderValue(name, value);
                    if (lower === "content-length" && !regExpTest(/^[0-9]+$/, text)) {
                        throw h2Error(
                            "ERR_HTTP2_INVALID_HEADER_VALUE",
                            `Invalid content-length value for "${name}"`,
                            makeTypeError,
                        );
                    }
                    appendHeaderPair(collector, lower, text);
                    continue;
                }
                const values = arrayIsArray(value) ? value : [value];
                for (let j = 0; j < values.length; j++) {
                    appendHeaderPair(collector, lower, stringifyH2HeaderValue(name, values[j]));
                }
            }
            const out = collector.pairs;
            let hasProtocol = false;
            let methodValue = null;
            for (let i = 0; i < out.length; i++) {
                if (out[i][0] === ":protocol") hasProtocol = true;
                if (out[i][0] === ":method") methodValue = out[i][1];
            }
            if (hasProtocol && methodValue !== "CONNECT") {
                throw h2Error(
                    "ERR_HTTP2_INVALID_PSEUDOHEADER",
                    "The \":protocol\" pseudo-header requires \":method\": \"CONNECT\"",
                    makeTypeError,
                );
            }
            for (let i = 0; i < out.length; i++) {
                Object.freeze(out[i]);
            }
            Object.freeze(out);
            Object.freeze(sensitive);
            return { pairs: out, sensitive };
        }

        function headersFromPairs(pairs) {
            const out = objectCreate(null);
            for (let i = 0; i < pairs.length; i++) {
                const name = pairs[i][0];
                const value = pairs[i][1];
                if (name === "set-cookie") {
                    if (!hasOwn(out, name)) defineDataProp(out, name, [value]);
                    else defineDataProp(out[name], out[name].length, value);
                } else if (hasOwn(out, name)) {
                    const existing = out[name];
                    if (arrayIsArray(existing)) defineDataProp(existing, existing.length, value);
                    else defineDataProp(out, name, [existing, value]);
                } else {
                    defineDataProp(out, name, value);
                }
            }
            return out;
        }

        function h2HexDigit(code) {
            if (code >= 48 && code <= 57) return code - 48;
            if (code >= 97 && code <= 102) return code - 87;
            if (code >= 65 && code <= 70) return code - 55;
            return -1;
        }

        // Node's base64 and base64url decoders accept both the standard and the
        // URL-safe alphabets, and skip any other character. Keeping a single
        // table for both modes makes sizing and encoding agree with Node and
        // with each other.
        function h2Base64Value(code) {
            if (code >= 65 && code <= 90) return code - 65;
            if (code >= 97 && code <= 122) return code - 71;
            if (code >= 48 && code <= 57) return code + 4;
            if (code === 43 || code === 45) return 62; // "+" or "-"
            if (code === 47 || code === 95) return 63; // "/" or "_"
            return -1;
        }

        // Exact encoded byte length of a string, computed by scanning code units
        // only. This runs before the write budget is reserved, so it must not
        // allocate a Buffer or call into the host `Buffer.byteLength` (which
        // copies the string across the Rust boundary).
        //
        // Work is bounded before any reservation: the raw code-unit count is
        // capped, and each decoder stops as soon as the byte count can no longer
        // fit the 16 MiB write limit. A huge malformed hex/base64 prefix can
        // therefore neither scan unbounded input nor size an oversized copy.
        function h2StringByteLength(text, encoding) {
            const enc = normalizeEncoding(encoding, "utf8");
            if (text.length > H2_MAX_ENCODING_INPUT_CHARS) {
                throw h2StringLimitError();
            }
            if (enc === "utf16le") return requireWriteBytes(text.length * 2);
            if (enc === "latin1" || enc === "ascii") {
                return requireWriteBytes(text.length);
            }
            if (enc === "hex") {
                let bytes = 0;
                // Node decodes hex over the low byte of each code unit and stops
                // at the first invalid pair.
                for (let i = 0; i + 1 < text.length; i += 2) {
                    if (h2HexDigit(text.charCodeAt(i) & 0xff) < 0 ||
                        h2HexDigit(text.charCodeAt(i + 1) & 0xff) < 0) {
                        break;
                    }
                    bytes = requireWriteBytes(bytes + 1);
                }
                return bytes;
            }
            if (enc === "base64" || enc === "base64url") {
                let units = 0;
                for (let i = 0; i < text.length; i++) {
                    // Node's decode table is indexed by the low byte of each
                    // code unit.
                    const code = text.charCodeAt(i) & 0xff;
                    if (code === 61) break; // "=" padding terminates the payload
                    if (h2Base64Value(code) >= 0) {
                        units += 1;
                        requireWriteBytes((units * 3) >>> 2);
                    }
                }
                return (units * 3) >>> 2;
            }
            let bytes = 0;
            for (let i = 0; i < text.length; i++) {
                const code = text.charCodeAt(i);
                if (code < 0x80) {
                    bytes += 1;
                } else if (code < 0x800) {
                    bytes += 2;
                } else if (code >= 0xd800 && code <= 0xdfff) {
                    const next = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
                    if (code <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) {
                        bytes += 4;
                        i += 1;
                    } else {
                        // Any lone surrogate encodes as U+FFFD.
                        bytes += 3;
                    }
                } else {
                    // BMP code point.
                    bytes += 3;
                }
                requireWriteBytes(bytes);
            }
            return bytes;
        }

        function requireWriteBytes(bytes) {
            if (bytes > H2_MAX_WRITE_CHUNK) throw h2StringLimitError();
            return bytes;
        }

        function h2StringLimitError() {
            return h2Error(
                "ERR_OUT_OF_RANGE",
                "HTTP/2 write chunk exceeds 16 MiB limit",
                makeRangeError,
            );
        }

        // Pure-JS encoders: each writes straight into a caller-sized
        // `Uint8Array` and reports the exact byte count. No string ever crosses
        // the host FFI boundary, so a large malformed input cannot trigger an
        // unbudgeted native copy.
        function h2EncodeUtf8(text, out) {
            let o = 0;
            for (let i = 0; i < text.length; i++) {
                const code = text.charCodeAt(i);
                if (code < 0x80) {
                    out[o++] = code;
                } else if (code < 0x800) {
                    out[o++] = 0xc0 | (code >> 6);
                    out[o++] = 0x80 | (code & 0x3f);
                } else if (code >= 0xd800 && code <= 0xdfff) {
                    const next = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
                    if (code <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) {
                        const point = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
                        out[o++] = 0xf0 | (point >> 18);
                        out[o++] = 0x80 | ((point >> 12) & 0x3f);
                        out[o++] = 0x80 | ((point >> 6) & 0x3f);
                        out[o++] = 0x80 | (point & 0x3f);
                        i += 1;
                    } else {
                        out[o++] = 0xef;
                        out[o++] = 0xbf;
                        out[o++] = 0xbd;
                    }
                } else {
                    out[o++] = 0xe0 | (code >> 12);
                    out[o++] = 0x80 | ((code >> 6) & 0x3f);
                    out[o++] = 0x80 | (code & 0x3f);
                }
            }
            return o;
        }

        function h2EncodeUtf16Le(text, out) {
            let o = 0;
            for (let i = 0; i < text.length; i++) {
                const code = text.charCodeAt(i);
                out[o++] = code & 0xff;
                out[o++] = (code >> 8) & 0xff;
            }
            return o;
        }

        function h2EncodeSingleByte(text, out) {
            let o = 0;
            for (let i = 0; i < text.length; i++) {
                out[o++] = text.charCodeAt(i) & 0xff;
            }
            return o;
        }

        function h2EncodeHex(text, out) {
            let o = 0;
            for (let i = 0; i + 1 < text.length; i += 2) {
                const hi = h2HexDigit(text.charCodeAt(i) & 0xff);
                if (hi < 0) break;
                const lo = h2HexDigit(text.charCodeAt(i + 1) & 0xff);
                if (lo < 0) break;
                out[o++] = (hi << 4) | lo;
            }
            return o;
        }

        function h2EncodeBase64(text, out) {
            let o = 0;
            let group = 0;
            let acc = 0;
            for (let i = 0; i < text.length; i++) {
                // Node indexes its decode table by the low byte of each code
                // unit, so non-ASCII code units can alias alphabet characters.
                const code = text.charCodeAt(i) & 0xff;
                if (code === 61) break; // "=" terminates the payload
                const value = h2Base64Value(code);
                if (value < 0) continue;
                acc = (acc << 6) | value;
                group += 1;
                if (group === 4) {
                    out[o++] = (acc >> 16) & 0xff;
                    out[o++] = (acc >> 8) & 0xff;
                    out[o++] = acc & 0xff;
                    acc = 0;
                    group = 0;
                }
            }
            if (group === 2) {
                out[o++] = (acc >> 4) & 0xff;
            } else if (group === 3) {
                out[o++] = (acc >> 10) & 0xff;
                out[o++] = (acc >> 2) & 0xff;
            }
            return o;
        }

        // Encodes `text` into exactly `expectedLen` bytes, the length
        // `h2StringByteLength` computed before the write budget was reserved.
        // The string is never handed to a host op.
        function encodeH2String(text, encoding, expectedLen) {
            const enc = normalizeEncoding(encoding, "utf8");
            const out = new makeUint8Array(expectedLen);
            let written;
            if (enc === "utf16le") written = h2EncodeUtf16Le(text, out);
            else if (enc === "latin1" || enc === "ascii") written = h2EncodeSingleByte(text, out);
            else if (enc === "hex") written = h2EncodeHex(text, out);
            else if (enc === "base64" || enc === "base64url") written = h2EncodeBase64(text, out);
            else written = h2EncodeUtf8(text, out);
            if (written !== expectedLen) {
                // Sizing and encoding are pure functions of the same input, so a
                // mismatch means an internal bug rather than guest data.
                throw h2Error(
                    "ERR_INVALID_ARG_VALUE",
                    "HTTP/2 string encoding produced an unexpected length",
                );
            }
            return out;
        }

        // Validates type, shared backing and size without copying or encoding.
        // Called before the write budget is reserved so oversized or unsafe
        // chunks never allocate anything.
        function h2WriteByteLength(chunk, encoding) {
            if (typeof chunk === "string") {
                return h2StringByteLength(chunk, encoding);
            }
            const view = readViewSlice(chunk);
            if (view !== null) {
                if (isSharedArrayBuffer(view.buffer)) {
                    throw h2Error(
                        "ERR_INVALID_ARG_TYPE",
                        "HTTP/2 writes must not use a SharedArrayBuffer",
                        makeTypeError,
                    );
                }
                if (view.length > H2_MAX_WRITE_CHUNK) {
                    throw h2Error(
                        "ERR_OUT_OF_RANGE",
                        "HTTP/2 write chunk exceeds 16 MiB limit",
                        makeRangeError,
                    );
                }
                return view.length;
            }
            if (isRealArrayBuffer(chunk)) {
                if (isSharedArrayBuffer(chunk)) {
                    throw h2Error(
                        "ERR_INVALID_ARG_TYPE",
                        "HTTP/2 writes must not use a SharedArrayBuffer",
                        makeTypeError,
                    );
                }
                if (chunk.byteLength > H2_MAX_WRITE_CHUNK) {
                    throw h2Error(
                        "ERR_OUT_OF_RANGE",
                        "HTTP/2 write chunk exceeds 16 MiB limit",
                        makeRangeError,
                    );
                }
                return chunk.byteLength;
            }
            throw h2Error(
                "ERR_INVALID_ARG_TYPE",
                "data must be a string, TypedArray, DataView, or ArrayBuffer",
                makeTypeError,
            );
        }

        function h2WriteBytes(chunk, encoding, byteLen) {
            // Type, shared backing and the 16 MiB limit were enforced by
            // `h2WriteByteLength` before the budget was reserved. Strings are
            // encoded in pure JS into exactly `byteLen` bytes so no string ever
            // crosses the host FFI boundary; binary chunks are sliced once here.
            // The native op then performs the single charged copy.
            const bytes = typeof chunk === "string"
                ? encodeH2String(chunk, encoding, byteLen)
                : toBytes(chunk, encoding);
            if (isSharedArrayBuffer(bytes.buffer)) {
                throw h2Error(
                    "ERR_INVALID_ARG_TYPE",
                    "HTTP/2 writes must not use a SharedArrayBuffer",
                    makeTypeError,
                );
            }
            if (bytes.length > H2_MAX_WRITE_CHUNK) {
                throw h2Error(
                    "ERR_OUT_OF_RANGE",
                    "HTTP/2 write chunk exceeds 16 MiB limit",
                    makeRangeError,
                );
            }
            return bytes;
        }

        // ----- session -------------------------------------------------------
        class Http2Session extends EventEmitter {
            constructor() {
                super();
                this.destroyed = false;
                this.closed = false;
                this.connecting = false;
                this.timeout = 0;
                this._timeoutTimer = null;
                this._closeEmitted = false;
                wmSet(h2SessionStates, this, {
                    id: 0,
                    ref: true,
                    pending: new makeSet(),
                    closeRequested: false,
                    // True once this object initiated close/destroy, so a native
                    // "terminal state lost" error from the pump is the expected
                    // end of an intentionally torn-down session.
                    closedLocally: false,
                    streams: new makeSet(),
                    pingPending: false,
                    // Private waiters settled by the direct continuation on the
                    // raw connect op. No derived promise is ever consulted for
                    // the routing id.
                    connectWaiters: [],
                    connectError: null,
                    nextStreamID: 1,
                    localSettings: getDefaultSettings(),
                });
            }

            _touch() {
                if (!(this.timeout > 0) || timersMod === null || this.destroyed) return;
                if (this._timeoutTimer !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
                this._timeoutTimer = timersMod.setTimeout(() => {
                    this._timeoutTimer = null;
                    if (!this.destroyed) this.emit("timeout");
                }, this.timeout);
                if (!h2SessionStateOf(this).ref) {
                    this._timeoutTimer.unref();
                }
            }

            _emitClose(destroyStreams) {
                if (this._closeEmitted) return;
                this._closeEmitted = true;
                this.closed = true;
                this.destroyed = true;
                if (this._timeoutTimer !== null && timersMod !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
                const state = h2SessionStateOf(this);
                if (state.id !== 0 && typeof host.http2SessionDestroy === "function") {
                    // Teardown must never abort `_emitClose` (and strand the
                    // "close" emission or a pending close callback), even if
                    // the native call throws synchronously.
                    try {
                        ignoreRejection(host.http2SessionDestroy(state.id));
                    } catch {}
                }
                if (destroyStreams && setSize(state.streams) > 0) {
                    const active = setValueList(state.streams);
                    setClear(state.streams);
                    const error = h2Error("ERR_HTTP2_STREAM_ERROR", "HTTP/2 session closed");
                    for (let i = 0; i < active.length; i++) {
                        if (active[i].destroyed) continue;
                        // A stream whose response already ended is not a failure;
                        // only tear down unfinished exchanges with an error.
                        if (active[i].readableEnded) active[i].destroy();
                        else active[i].destroy(error);
                    }
                }
                this.emit("close");
            }

            setTimeout(msecs, callback) {
                const timeout = Number(msecs);
                if (this._timeoutTimer !== null && timersMod !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
                this.timeout = timeout;
                if (timeout > 0) this._touch();
                if (typeof callback === "function") this.once("timeout", callback);
                return this;
            }

            ref() {
                setSessionRef(this, true);
                return this;
            }

            unref() {
                setSessionRef(this, false);
                return this;
            }

            get pendingSettingsAck() {
                // Both backends ACK the initial SETTINGS inside their native
                // engine before the first JS event; no SETTINGS update remains
                // observable to the caller.
                return false;
            }

            setLocalWindowSize(size) {
                const value = Number(size);
                if (!numberIsInteger(value) || value < 0 || value > 0x7fffffff) {
                    throw h2Error(
                        "ERR_OUT_OF_RANGE",
                        "HTTP/2 window size must be an integer between 0 and 2^31-1",
                        makeRangeError,
                    );
                }
                throw h2Error(
                    "ERR_NOT_IMPLEMENTED",
                    "post-handshake SETTINGS window updates are not supported by either backend; pass settings to connect()/listen()",
                );
            }

            get state() {
                const state = h2SessionStateOf(this);
                const settings = state.localSettings || getDefaultSettings();
                return {
                    effectiveLocalWindowSize: settings.initialWindowSize,
                    effectiveRecvDataLength: 0,
                    nextStreamID: this instanceof ClientHttp2Session ? state.nextStreamID : 0,
                    localWindowSize: settings.initialWindowSize,
                    lastProcStreamID: 0,
                    remoteWindowSize: settings.initialWindowSize,
                    deflateDynamicTableSize: settings.headerTableSize,
                    inflateDynamicTableSize: settings.headerTableSize,
                };
            }
        }

        function yieldSessionTick(state) {
            return new NativePromise((resolve) => {
                if (timersMod === null) scheduleMicrotask(resolve);
                else {
                    const timer = timersMod.setTimeout(resolve, 0);
                    if (!state.ref) timer.unref();
                }
            });
        }

        async function waitForReadableEnd(state, deadline = Infinity) {
            while (dateNow() < deadline) {
                let pending = false;
                const streams = setValueList(state.streams);
                for (let i = 0; i < streams.length; i++) {
                    const stream = streams[i];
                    if (!stream.destroyed && !stream.readableEnded) {
                        pending = true;
                        break;
                    }
                }
                if (!pending) return;
                await yieldSessionTick(state);
            }
        }

        class ClientHttp2Session extends Http2Session {
            constructor(authority, options) {
                if (typeof host.http2Connect !== "function") {
                    throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 client transport is unavailable");
                }
                super();
                this.connecting = true;
                this.alpnProtocol = false;
                this.encrypted = false;
                this.protocol = null;
                this.socket = null;
                const state = h2SessionStateOf(this);
                state.authority = String(authority);
                state.options = options && typeof options === "object"
                    ? copyNullProto(options)
                    : objectCreate(null);
                const local = getDefaultSettings();
                const suppliedSettings = ownOpt(state.options, "settings");
                if (suppliedSettings && typeof suppliedSettings === "object") {
                    const names = objectKeys(suppliedSettings);
                    for (let i = 0; i < names.length; i++) {
                        const name = names[i];
                        if (hasOwn(local, name)) defineDataProp(local, name, suppliedSettings[name]);
                    }
                }
                state.localSettings = local;
                this._startConnect();
            }

            _startConnect() {
                const state = h2SessionStateOf(this);
                if (typeof state.options.createConnection === "function") {
                    const error = h2Error(
                        "ERR_NOT_IMPLEMENTED",
                        "node:http2 connect() does not support createConnection() yet",
                    );
                    settleConnectWaiters(state, error);
                    scheduleMicrotask(() => {
                        this.connecting = false;
                        this.destroyed = true;
                        try {
                            this.emit("error", error);
                        } finally {
                            this._emitClose(true);
                        }
                    });
                    return;
                }
                const options = copyNullProto(state.options);
                delete options.createConnection;
                let rawConnect;
                try {
                    rawConnect = host.http2Connect(state.authority, options);
                } catch (error) {
                    settleConnectWaiters(state, error);
                    this.connecting = false;
                    this.destroyed = true;
                    throw error;
                }
                trackSessionOp(this, rawConnect);
                // Register the continuation directly on the raw host promise. The
                // derived promise the intrinsic creates is discarded: only this
                // callback may install `state.id`, and it validates the native
                // payload instead of trusting a species-constructed fulfillment.
                continueNative(
                    rawConnect,
                    (info) => {
                        const nativeId = info !== null && typeof info === "object" &&
                            numberIsInteger(info.id) && info.id > 0
                            ? info.id
                            : 0;
                        if (this.destroyed) {
                            if (nativeId > 0) {
                                try {
                                    ignoreRejection(host.http2SessionDestroy(nativeId));
                                } catch {}
                            }
                            settleConnectWaiters(state, h2Error(
                                "ERR_HTTP2_INVALID_SESSION",
                                "The session has been destroyed",
                            ));
                            return;
                        }
                        if (nativeId === 0) {
                            // A native connect always reports a positive integer
                            // session id. Anything else is a forged or truncated
                            // payload and must not become routing authority.
                            const error = h2Error(
                                "ERR_HTTP2_SESSION_ERROR",
                                "HTTP/2 connect did not report a native session id",
                            );
                            this.connecting = false;
                            this.destroyed = true;
                            settleConnectWaiters(state, error);
                            try {
                                this.emit("error", error);
                            } finally {
                                this._emitClose(true);
                            }
                            return;
                        }
                        state.id = nativeId;
                        if (!state.ref) setSessionRef(this, false);
                        this.connecting = false;
                        this.alpnProtocol = info.alpnProtocol ?? false;
                        this.encrypted = Boolean(info.encrypted);
                        this.protocol = info.protocol ?? null;
                        this.socket = createSessionSocket(this, info);
                        settleConnectWaiters(state, null);
                        this.emit("connect", this, this.socket);
                        // `_pump` is fire-and-forget: a throwing listener or
                        // teardown step inside it must never surface as an
                        // unhandled rejection.
                        ignoreRejection(this._pump());
                    },
                    (error) => {
                        this.connecting = false;
                        this.destroyed = true;
                        settleConnectWaiters(state, error);
                        try {
                            this.emit("error", error);
                        } finally {
                            this._emitClose(true);
                        }
                    },
                );
            }

            async _pump() {
                const state = h2SessionStateOf(this);
                while (!this.destroyed) {
                    let event;
                    try {
                        event = await awaitIntrinsic(trackSessionOp(this, host.http2SessionNext(state.id)));
                    } catch (error) {
                        // A caller-initiated close/destroy removes the native
                        // terminal state on purpose; the resulting lost-state
                        // error is the expected end of that session, not a fault.
                        const expectedClose = state.closedLocally
                            && error && error.code === "ERR_HTTP2_SESSION_ERROR";
                        try {
                            if (!expectedClose && !this.destroyed) this.emit("error", error);
                        } finally {
                            // A throwing "error" listener (including the
                            // no-listener throw) must not skip teardown.
                            try {
                                this._emitClose(true);
                            } catch {}
                        }
                        break;
                    }
                    if (event === null) {
                        if (!state.closeRequested) {
                            try {
                                this._emitClose(true);
                            } catch {}
                        }
                        break;
                    }
                    this._touch();
                    if (event.type === "goaway") {
                        this.emit("goaway", event.code, event.lastStreamId, null);
                    } else if (event.type === "error") {
                        this.emit(
                            "error",
                            h2Error(event.code || "ERR_HTTP2_STREAM_ERROR", event.message || "HTTP/2 session error"),
                        );
                    } else if (event.type === "close") {
                        if (!state.closeRequested) {
                            if (event.drained) {
                                // Native end events can already be queued without
                                // their JS stream pumps having run yet.
                                await waitForReadableEnd(state, dateNow() + 1000);
                            }
                            try {
                                this._emitClose(true);
                            } catch {}
                        }
                        break;
                    }
                }
            }

            request(headers, options) {
                const state = h2SessionStateOf(this);
                if (this.destroyed) {
                    throw h2Error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
                }
                if (state.closeRequested) {
                    throw h2Error("ERR_HTTP2_INVALID_SESSION", "The session is closing");
                }
                const normalized = normalizeH2Headers(headers);
                const opts = options && typeof options === "object" ? options : {};
                const stream = new ClientHttp2Stream(this, normalized, opts);
                state.nextStreamID += 2;
                setAdd(state.streams, stream);
                if (state.id !== 0) {
                    issueRequest(this, stream, state.id);
                    return stream;
                }
                if (state.connectError !== null) {
                    const error = state.connectError;
                    scheduleMicrotask(() => stream.destroy(error));
                    return stream;
                }
                // Before connect, wait for the id the native completion stored in
                // private state. The thunk reads `state.id` itself; no derived
                // promise payload is treated as routing authority.
                defineDataProp(state.connectWaiters, state.connectWaiters.length, [
                    () => issueRequest(this, stream, state.id),
                    (error) => stream.destroy(error),
                ]);
                return stream;
            }

            settings(settings, callback) {
                let opts = settings;
                let cb = callback;
                if (typeof settings === "function") {
                    cb = settings;
                    opts = undefined;
                }
                const state = h2SessionStateOf(this);
                try {
                    getPackedSettings(opts);
                } catch (error) {
                    if (typeof cb === "function") {
                        scheduleMicrotask(() => cb(error));
                        return;
                    }
                    throw error;
                }
                const names = opts && typeof opts === "object"
                    ? arrayFilterFn(objectKeys(opts), (name) => opts[name] !== undefined)
                    : [];
                if (names.length > 0) {
                    // h2 0.4.21 exposes no general client SETTINGS sender. Applying
                    // only some fields and ACKing the rest would fabricate success.
                    const error = h2Error(
                        "ERR_NOT_IMPLEMENTED",
                        "session.settings() updates are not supported by the current backends; pass settings to connect()",
                    );
                    if (typeof cb === "function") {
                        scheduleMicrotask(() => cb(error));
                        return;
                    }
                    throw error;
                }
                const deliver = () => {
                    this._touch();
                    if (typeof cb === "function") {
                        scheduleMicrotask(() => cb(null, copyNullProto(state.localSettings), 0));
                    }
                };
                if (this.destroyed) {
                    const error = h2Error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
                    if (typeof cb === "function") {
                        scheduleMicrotask(() => cb(error));
                        return;
                    }
                    throw error;
                }
                if (state.id === 0) {
                    if (state.connectError !== null) {
                        const error = state.connectError;
                        if (typeof cb === "function") {
                            scheduleMicrotask(() => cb(error));
                            return;
                        }
                        throw error;
                    }
                    thenIntrinsic(whenConnected(this), deliver, (error) => {
                        if (typeof cb === "function") cb(error);
                    });
                    return;
                }
                deliver();
            }

            ping(payload, callback) {
                let cb = callback;
                let pingView = null;
                if (typeof payload === "function") {
                    cb = payload;
                } else if (payload !== undefined) {
                    pingView = readViewSlice(payload);
                    if (pingView === null) {
                        throw h2Error(
                            "ERR_INVALID_ARG_TYPE",
                            "The \"payload\" argument must be a Buffer, TypedArray, or DataView",
                            makeTypeError,
                        );
                    }
                    if (pingView.byteLength !== 8) {
                        throw h2Error(
                            "ERR_HTTP2_PING_LENGTH",
                            "HTTP/2 PING payload must be exactly 8 bytes",
                            makeRangeError,
                        );
                    }
                    if (isV8 && pingView.some((byte) => byte !== 0)) {
                        // h2 0.4.21 routes PINGs through `Ping::opaque()` and
                        // discards any payload. Accepting a non-zero payload
                        // would silently corrupt caller data.
                        throw h2Error(
                            "ERR_NOT_IMPLEMENTED",
                            "the h2 0.4.21 V8 client cannot carry a custom PING payload; only the QuickJS (simoom-h2) transport can",
                        );
                    }
                }
                if (typeof cb !== "function") {
                    throw h2Error("ERR_INVALID_ARG_TYPE", "callback must be a function", makeTypeError);
                }
                const state = h2SessionStateOf(this);
                if (this.destroyed) {
                    throw h2Error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
                }
                if (state.pingPending) return false;
                state.pingPending = true;
                const run = async () => {
                    if (state.id === 0) await awaitIntrinsic(whenConnected(this));
                    const payload = pingView ?? ZERO_PING_PAYLOAD;
                    const duration = await awaitIntrinsic(trackSessionOp(this,
                        host.http2SessionPing(state.id, payload),
                    ));
                    this._touch();
                    // Clear before invoking the callback so a follow-up
                    // ping() in the same turn is not refused.
                    state.pingPending = false;
                    cb(null, duration, payload);
                };
                thenIntrinsic(
                    thenIntrinsic(run(), undefined, (error) => cb(error)),
                    () => {
                        state.pingPending = false;
                    },
                    () => {
                        state.pingPending = false;
                    },
                );
                return true;
            }

            goaway(code = 0, lastStreamID, opaqueData) {
                if (!numberIsInteger(code) || code < 0 || code > 0xffffffff) {
                    throw h2Error(
                        "ERR_OUT_OF_RANGE",
                        "GOAWAY code must be an unsigned 32-bit integer",
                        makeRangeError,
                    );
                }
                if (lastStreamID !== undefined) {
                    // Neither h2 0.4.21 nor simoom-h2 0.2.0 lets the caller
                    // override the last processed stream id.
                    throw h2Error(
                        "ERR_NOT_IMPLEMENTED",
                        "custom GOAWAY last-stream IDs are not supported",
                    );
                }
                let debug;
                if (opaqueData !== undefined) {
                    const view = readViewSlice(opaqueData);
                    if (view === null) {
                        throw h2Error(
                            "ERR_INVALID_ARG_TYPE",
                            "The \"opaqueData\" argument must be a Buffer, TypedArray, or DataView",
                            makeTypeError,
                        );
                    }
                    if (view.byteLength > 4096) {
                        throw h2Error(
                            "ERR_OUT_OF_RANGE",
                            "GOAWAY debug data must not exceed 4096 bytes",
                            makeRangeError,
                        );
                    }
                    if (isV8) {
                        // h2 0.4.21's `abrupt_shutdown` carries only a reason.
                        throw h2Error(
                            "ERR_NOT_IMPLEMENTED",
                            "the h2 0.4.21 V8 client cannot carry GOAWAY debug data",
                        );
                    }
                    debug = view;
                }
                const state = h2SessionStateOf(this);
                if (this.destroyed || this.closed) return;
                this.closed = true;
                if (typeof host.http2SessionGoaway !== "function") {
                    throw h2Error(
                        "ERR_NOT_IMPLEMENTED",
                        "client GOAWAY control is unavailable in this build",
                    );
                }
                try {
                    ignoreRejection(trackSessionOp(this,
                        host.http2SessionGoaway(state.id, code, debug),
                    ));
                } catch {}
            }

            close(callback) {
                const cb = typeof callback === "function" ? callback : null;
                if (this.destroyed) {
                    if (cb) scheduleMicrotask(cb);
                    return;
                }
                const state = h2SessionStateOf(this);
                if (state.closeRequested) {
                    if (cb) {
                        if (this._closeEmitted) scheduleMicrotask(cb);
                        else this.once("close", cb);
                    }
                    return;
                }
                state.closeRequested = true;
                state.closedLocally = true;
                const waitForAttach = async () => {
                    // A request created in the same turn as close() may not have
                    // reached the native table yet; let it attach so the graceful
                    // drain sees it.
                    const deadline = dateNow() + 1000;
                    for (;;) {
                        if (this.destroyed || state.connectError !== null) return;
                        let pending = false;
                        const pendingStreams = setValueList(state.streams);
                        for (let i = 0; i < pendingStreams.length; i++) {
                            const stream = pendingStreams[i];
                            const streamState = h2StreamStateOf(stream);
                            if (!stream.destroyed && streamState.sid === 0) {
                                pending = true;
                                break;
                            }
                        }
                        if (!pending || dateNow() >= deadline) return;
                        await yieldSessionTick(state);
                    }
                };
                const run = async () => {
                    try {
                        await waitForAttach();
                        let sessionId = state.id;
                        if (sessionId === 0 && state.connectError === null && !this.destroyed) {
                            // Still connecting: wait for the private id, not a derived
                            // promise payload.
                            try {
                                await awaitIntrinsic(whenConnected(this));
                            } catch {}
                            sessionId = state.id;
                        }
                        if (sessionId !== 0) {
                            // Rev #1: graceful close waits for active
                            // streams to complete naturally instead of
                            // aborting them at a 1 s JS deadline. The
                            // native graceful close is started now; it
                            // settles once the wire streams finish and
                            // the session table drains. Some healthy
                            // streams never let it settle on their own
                            // (e.g. the writable side was never ended),
                            // so completion is also detected on the wire
                            // itself: a stream is still in flight while
                            // its response has not ended (`recvEnded`).
                            // JS backpressure (`paused`, the pump parked
                            // because the readable buffer hit its
                            // high-water mark) is NOT wire completion:
                            // the peer may still be sending, and treating
                            // a paused stream as done would destroy it
                            // under a slow reader. A slow response
                            // therefore keeps this wait alive for as
                            // long as it legitimately takes.
                            let closeError = null;
                            let closeDone = false;
                            try {
                                const closing = trackSessionOp(this, host.http2SessionClose(sessionId));
                                thenIntrinsic(closing, () => {
                                    closeDone = true;
                                }, (error) => {
                                    closeError = error;
                                    closeDone = true;
                                });
                            } catch (error) {
                                closeError = error;
                                closeDone = true;
                            }
                            while (!closeDone && !this.destroyed) {
                                let wirePending = false;
                                const activeStreams = setValueList(state.streams);
                                for (let i = 0; i < activeStreams.length; i++) {
                                    const stream = activeStreams[i];
                                    if (stream.destroyed || stream.readableEnded) continue;
                                    const streamState = h2StreamStateOf(stream);
                                    if (!streamState.recvEnded) {
                                        wirePending = true;
                                        break;
                                    }
                                }
                                if (!wirePending) break;
                                await yieldSessionTick(state);
                            }
                            // Bounded flush grace: the native close op
                            // itself sleeps briefly after its drain to let
                            // the connection driver flush queued frames.
                            // Give it that window to settle now that the
                            // wire streams are done, so `_emitClose`'s
                            // destroy cannot race unsent buffered frames.
                            // This bound never applies to a still-active
                            // stream — the loop above already waited for
                            // those, however long they took.
                            {
                                const flushDeadline = dateNow() + 1000;
                                while (!closeDone && !this.destroyed && dateNow() < flushDeadline) {
                                    await yieldSessionTick(state);
                                }
                            }
                            if (closeError !== null && !this.destroyed) {
                                try {
                                    this.emit("error", closeError);
                                } catch {}
                            }
                            // Every stream has finished on the wire (or
                            // the native close settled). Bound ONLY the
                            // readable-end drain: a completed response the
                            // JS side simply never read never sets
                            // `readableEnded`, and waiting for it unbounded
                            // would strand the close callback (NH2-08).
                            // `_emitClose` below destroys any such unread
                            // stream after the bound.
                            await waitForReadableEnd(state, dateNow() + 1000);
                            return;
                        }
                        // NH2-08: bound the drain wait (the session pump
                        // already uses 1 s). An unread response body never
                        // sets `readableEnded`, so an unbounded poll would
                        // spin a 0 ms timer forever and never fire the
                        // callback; `_emitClose` below destroys the rest.
                        await waitForReadableEnd(state, dateNow() + 1000);
                    } catch {
                        // A failed close handshake (or a throwing "error"
                        // listener) must never strand the close callback or
                        // surface as an unhandled rejection.
                    } finally {
                        try {
                            this._emitClose(true);
                        } catch {}
                        if (cb) cb();
                    }
                };
                // Fire-and-forget: attach a rejection handler through the
                // captured intrinsic so `run()` can never reject unhandled
                // (e.g. if the callback itself throws).
                try {
                    ignoreRejection(run());
                } catch {}
            }

            destroy(error, callback) {
                let err = error;
                let cb = callback;
                if (typeof error === "function") {
                    cb = error;
                    err = undefined;
                }
                if (this.destroyed) {
                    if (cb) scheduleMicrotask(cb);
                    return;
                }
                const state = h2SessionStateOf(this);
                state.closedLocally = true;
                if (state.id !== 0) {
                    try {
                        ignoreRejection(trackSessionOp(this, host.http2SessionDestroy(state.id)));
                    } catch {}
                }
                try {
                    if (err) this.emit("error", err);
                } finally {
                    this._emitClose(true);
                }
                if (cb) scheduleMicrotask(cb);
            }
        }

        // Native socket facade built from the connect op's own payload. It does
        // not carry or decide routing ids.
        function createSessionSocket(session, info) {
            const socket = {
                encrypted: session.encrypted,
                alpnProtocol: session.alpnProtocol,
                remoteAddress: info.remoteAddress ?? undefined,
                remotePort: info.remotePort ?? undefined,
                localAddress: info.localAddress ?? undefined,
                localPort: info.localPort ?? undefined,
                remoteFamily: info.remoteAddress && info.remoteAddress.indexOf(":") !== -1 ? "IPv6" : "IPv4",
                destroy: () => session.destroy(),
                address: () => ({
                    address: info.localAddress ?? "0.0.0.0",
                    family: info.localAddress && info.localAddress.indexOf(":") !== -1 ? "IPv6" : "IPv4",
                    port: info.localPort ?? 0,
                }),
                getPeerCertificate: () => ({}),
            };
            socket.setTimeout = (ms, cb) => {
                session.setTimeout(ms, cb);
                return socket;
            };
            socket.ref = () => {
                session.ref();
                return socket;
            };
            socket.unref = () => {
                session.unref();
                return socket;
            };
            return socket;
        }

        // Issues the native request with a session id read from private state,
        // then installs the native stream id only inside this direct
        // continuation on the raw host op promise. A derived promise's payload is
        // never consulted for routing.
        function issueRequest(session, stream, sessionId) {
            if (session.destroyed) {
                stream.destroy(h2Error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed"));
                return;
            }
            const streamState = h2StreamStateOf(stream);
            let rawRequest;
            try {
                rawRequest = host.http2Request(
                    sessionId,
                    streamState.pairs,
                    streamState.sensitive,
                    streamState.endStream,
                );
            } catch (error) {
                stream.destroy(error);
                return;
            }
            trackSessionOp(session, rawRequest);
            continueNative(
                rawRequest,
                (streamId) => attachStream(stream, streamId),
                (error) => stream.destroy(error),
            );
        }

        // ----- streams -------------------------------------------------------
        async function* iterateBody(stream) {
            stream.pause();
            let wake;
            const notify = () => wake?.();
            for (const event of ["readable", "end", "close", "error"]) stream.on(event, notify);
            try {
                while (true) {
                    if (stream.errored) throw stream.errored;
                    if (stream.destroyed || stream.readableEnded) return;
                    const ready = new Promise(resolve => { wake = resolve; });
                    const chunk = stream.read();
                    if (chunk !== null) yield chunk;
                    else if (!stream.destroyed && !stream.readableEnded) await ready;
                }
            } finally {
                for (const event of ["readable", "end", "close", "error"]) stream.removeListener(event, notify);
                if (!stream.destroyed && !stream.readableEnded) stream.destroy();
            }
        }

        class Http2Stream extends Duplex {
            constructor(options) {
                super({ allowHalfOpen: true, ...(options && typeof options === "object" ? options : {}) });
                this.id = 0;
                this.rstCode = undefined;
                this.aborted = false;
                this.headers = undefined;
                this.sentHeaders = undefined;
                this.rawTrailers = [];
                this._timeoutTimer = null;
                wmSet(h2StreamStates, this, {
                    session: null,
                    sid: 0,
                    attached: false,
                    pairs: Object.freeze([]),
                    sensitive: Object.freeze([]),
                    endStream: false,
                    writes: new makeSet(),
                    pendingWrites: [],
                    endRequested: false,
                    finalCallback: null,
                    closeCode: null,
                    nativeClosed: false,
                    sendFinished: false,
                    recvEnded: false,
                    pumping: false,
                    paused: false,
                    restart: false,
                });
                // Credit raw bytes only when Readable delivers or discards them,
                // before decoding can change the chunk's byte length.
                this[kReadableState].consume = (chunk) => {
                    if (chunk.byteLength > 0) this._acknowledgeBytes(chunk.byteLength);
                };
            }

            get session() {
                return h2StreamStateOf(this).session;
            }

            get state() {
                const state = h2StreamStateOf(this);
                let streamState = h2Constants.NGHTTP2_STREAM_STATE_OPEN;
                if (state.sendFinished && state.recvEnded) {
                    streamState = h2Constants.NGHTTP2_STREAM_STATE_CLOSED;
                } else if (state.sendFinished) {
                    streamState = h2Constants.NGHTTP2_STREAM_STATE_HALF_CLOSED_LOCAL;
                } else if (state.recvEnded) {
                    streamState = h2Constants.NGHTTP2_STREAM_STATE_HALF_CLOSED_REMOTE;
                }
                return {
                    id: state.sid,
                    weight: h2Constants.NGHTTP2_DEFAULT_WEIGHT,
                    sumDependencyWeight: 0,
                    localWindowSize: h2Constants.DEFAULT_SETTINGS_INITIAL_WINDOW_SIZE,
                    localClose: Boolean(state.sendFinished),
                    remoteClose: Boolean(state.recvEnded),
                    state: streamState,
                };
            }

            _read() {
                const state = h2StreamStateOf(this);
                if (state.paused && typeof this._startPump === "function") {
                    state.paused = false;
                    if (state.pumping) {
                        // The pump is between `push(false)` and its finally
                        // block; ask it to resume instead of losing the wakeup.
                        state.restart = true;
                        return;
                    }
                    this._startPump();
                }
            }

            _acknowledgeBytes(bytes) {
                const state = h2StreamStateOf(this);
                const session = state.session;
                if (state.sid === 0 || session === null || session.destroyed) return;
                const count = bytes >>> 0;
                if (count === 0) return;
                // Fire-and-forget: errors mean the stream/session already ended.
                try {
                    ignoreRejection(trackSessionOp(session,
                        host.http2StreamConsume(h2SessionStateOf(session).id, state.sid, count),
                    ));
                } catch {}
            }

            [Symbol.asyncIterator]() { return iterateBody(this); }

            read(size) {
                h2StreamStateOf(this).readRequested = true;
                return super.read(size);
            }

            _touch() {
                if (!(this.timeout > 0) || timersMod === null || this.destroyed) return;
                if (this._timeoutTimer !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
                this._timeoutTimer = timersMod.setTimeout(() => {
                    this._timeoutTimer = null;
                    if (!this.destroyed) this.emit("timeout");
                }, this.timeout);
                const session = h2StreamStateOf(this).session;
                if (session && !h2SessionStateOf(session).ref) {
                    this._timeoutTimer.unref();
                }
            }

            _clearTimeout() {
                if (this._timeoutTimer !== null && timersMod !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
            }

            setTimeout(msecs, callback) {
                const timeout = Number(msecs);
                this._clearTimeout();
                this.timeout = timeout;
                if (timeout > 0) this._touch();
                if (typeof callback === "function") this.once("timeout", callback);
                return this;
            }

            close(code = 0, callback) {
                let closeCode = code;
                let cb = callback;
                if (typeof code === "function") {
                    cb = code;
                    closeCode = 0;
                }
                if (this.destroyed) {
                    if (typeof cb === "function") scheduleMicrotask(cb);
                    return;
                }
                const state = h2StreamStateOf(this);
                state.closeCode = Number(closeCode) || 0;
                if (state.closeCode !== 0) {
                    this.rstCode = state.closeCode;
                    this.aborted = true;
                }
                this.destroy();
                if (typeof cb === "function") scheduleMicrotask(cb);
            }

            _destroy(error, callback) {
                const state = h2StreamStateOf(this);
                const session = state.session;
                this._clearTimeout();
                const pending = bootArrayFrom(state.writes);
                state.writes.clear();
                for (let i = 0; i < pending.length; i++) pending[i](h2DestroyedError());
                if (state.pendingWrites.length > 0) {
                    const queued = state.pendingWrites;
                    state.pendingWrites = [];
                    for (let i = 0; i < queued.length; i++) queued[i][3](h2DestroyedError());
                }
                if (typeof state.finalCallback === "function") {
                    const finalCallback = state.finalCallback;
                    state.finalCallback = null;
                    finalCallback(h2DestroyedError());
                }
                const cleanFinish = state.closeCode === null && state.sendFinished && state.recvEnded;
                const sessionId = session && state.sid !== 0
                    ? h2SessionStateOf(session).id
                    : 0;
                const willSendClose = !state.nativeClosed && !cleanFinish &&
                    state.sid !== 0 && session && !session.destroyed;
                if (willSendClose) {
                    state.nativeClosed = true;
                    const code = state.closeCode === null ? 8 : state.closeCode;
                    // A sync throw here must not skip the destroy callback
                    // below (which emits "close"); teardown is best-effort.
                    try {
                        ignoreRejection(trackSessionOp(session,
                            host.http2StreamClose(sessionId, state.sid, code),
                        ));
                    } catch {}
                } else if (sessionId !== 0 && session && !session.destroyed) {
                    // Clean finish or an already-terminal remote reset: drop the
                    // native consume/finished bookkeeping without another RST.
                    try {
                        ignoreRejection(trackSessionOp(session,
                            host.http2StreamRelease(sessionId, state.sid),
                        ));
                    } catch {}
                }
                if (session) {
                    setDelete(h2SessionStateOf(session).streams, this);
                }
                callback(error || null);
            }
        }

        class ClientHttp2Stream extends Http2Stream {
            constructor(session, normalized, options) {
                // `decodeStrings: false` keeps `Writable` from eagerly encoding
                // string chunks into `Buffer`s before `_write`: the chunk must
                // be sized and admitted against the write budget first.
                super({ autoDestroy: true, allowHalfOpen: true, decodeStrings: false });
                const state = h2StreamStateOf(this);
                state.session = session;
                state.pairs = normalized.pairs;
                state.sensitive = normalized.sensitive;
                state.endStream = ownOpt(options, "endStream") === true;
            }

            _write(chunk, encoding, callback) {
                const state = h2StreamStateOf(this);
                let byteLen;
                try {
                    byteLen = h2WriteByteLength(chunk, encoding);
                } catch (error) {
                    callback(error);
                    return;
                }
                let settled = false;
                const done = (error) => {
                    if (settled) return;
                    settled = true;
                    state.writes.delete(done);
                    callback(error);
                };
                state.writes.add(done);
                if (this.destroyed) {
                    done(h2DestroyedError());
                    return;
                }
                if (state.sid === 0) {
                    // Hold the caller's chunk/encoding until attach. Validation
                    // happened above; the budget reservation and the single copy
                    // happen later in `sendStreamWrite`.
                    defineDataProp(state.pendingWrites, state.pendingWrites.length, [chunk, encoding, byteLen, done]);
                    return;
                }
                thenIntrinsic(
                    sendStreamWrite(this, state, chunk, encoding, byteLen),
                    (error) => done(error),
                    (error) => done(error),
                );
            }

            _final(callback) {
                const state = h2StreamStateOf(this);
                const session = state.session;
                if (this.destroyed) {
                    callback(h2DestroyedError());
                    return;
                }
                if (state.endStream) {
                    // The request headers carried END_STREAM; finish the writable
                    // side locally so autoDestroy can reclaim the stream.
                    state.sendFinished = true;
                    callback();
                    return;
                }
                const done = (error) => {
                    if (state.finalCallback === done) state.finalCallback = null;
                    if (!error) {
                        state.sendFinished = true;
                        this._touch();
                        session._touch();
                    }
                    callback(error);
                };
                state.finalCallback = done;
                if (state.sid === 0) {
                    state.endRequested = true;
                    return;
                }
                // A sync throw from the native call must reach `done`, not
                // escape `_final` and strand the writable finish.
                try {
                    thenIntrinsic(
                        trackSessionOp(session,
                            host.http2StreamEnd(h2SessionStateOf(session).id, state.sid),
                        ),
                        () => done(),
                        (error) => done(error),
                    );
                } catch (error) {
                    done(error);
                }
            }

            _startPump() {
                const state = h2StreamStateOf(this);
                if (state.pumping || this.destroyed) return;
                state.pumping = true;
                const settle = () => {
                    state.pumping = false;
                    if (state.restart && !this.destroyed) {
                        state.restart = false;
                        this._startPump();
                    }
                };
                thenIntrinsic(
                    thenIntrinsic(this._pumpLoop(), undefined, (error) => {
                        this.destroy(error);
                    }),
                    settle,
                    settle,
                );
            }

            async _pumpLoop() {
                const state = h2StreamStateOf(this);
                const session = state.session;
                while (!this.destroyed && !state.paused) {
                    let event;
                    try {
                        event = await awaitIntrinsic(trackSessionOp(session,
                            host.http2StreamNext(h2SessionStateOf(session).id, state.sid),
                        ));
                    } catch (error) {
                        if (this.destroyed) return;
                        if (state.server && error?.code === "ERR_HTTP2_STREAM_CANCEL") return;
                        this.destroy(error);
                        return;
                    }
                    // The stream may have been destroyed locally while the
                    // native wait was parked; its pump must not emit
                    // secondary events or errors after teardown.
                    if (this.destroyed) return;
                    if (event === null) {
                        // A retired server stream ends cleanly here,
                        // mirroring the ERR_HTTP2_STREAM_CANCEL exemption
                        // above: slot retirement is how teardown settles a
                        // parked server waiter.
                        if (state.server) return;
                        // A missing native stream is only clean EOF if an
                        // explicit End event was already delivered. Otherwise it
                        // means the finished-event queue was discarded.
                        if (!state.recvEnded) {
                            this.destroy(h2Error(
                                "ERR_HTTP2_STREAM_CANCEL",
                                "HTTP/2 stream state was discarded before END_STREAM",
                            ));
                            return;
                        }
                        if (!this.readableEnded) this.push(null);
                        return;
                    }
                    this._touch();
                    session._touch();
                    if (event.type === "headers") {
                        const headers = headersFromPairs(event.headers);
                        defineDataProp(headers, ":status", event.status);
                        this.emit("headers", headers, event.flags ?? 0);
                    } else if (event.type === "response") {
                        const headers = headersFromPairs(event.headers);
                        defineDataProp(headers, ":status", event.status);
                        this.headers = headers;
                        this.emit("response", headers);
                    } else if (event.type === "data") {
                        const chunk = Buffer.from(event.data);
                        if (!this.push(chunk)) {
                            state.paused = true;
                            return;
                        }
                    } else if (event.type === "trailers") {
                        this.rawTrailers = flattenHeaderPairs(event.headers);
                        this.emit("trailers", headersFromPairs(event.headers));
                    } else if (event.type === "end") {
                        state.recvEnded = true;
                        if (!this.readableEnded) this.push(null);
                        return;
                    } else if (event.type === "reset" || event.type === "error") {
                        destroyFromPeer(this, state, event);
                        return;
                    } else {
                        throw new Error("unknown HTTP/2 stream event type: " + String(event.type));
                    }
                }
            }
        }

        function destroyFromPeer(stream, state, event) {
            if (stream.destroyed) return;
            state.nativeClosed = true;
            if (event.type === "reset") {
                stream.rstCode = event.code;
                stream.aborted = true;
                stream.destroy(event.code === 0 || event.code === 8 ? undefined : h2Error(
                    "ERR_HTTP2_STREAM_ERROR", `HTTP/2 stream reset with code ${event.code}`,
                ));
            } else {
                if (typeof event.reason === "number") stream.rstCode = event.reason;
                stream.destroy(h2Error(
                    event.code || "ERR_HTTP2_STREAM_ERROR", event.message || "HTTP/2 stream error",
                ));
            }
        }

        // Reserve isolate-wide write budget, encode/slice once, then commit.
        // Module-private so no guest-visible method can route writes; resolves
        // to `null` on success or an Error to hand to the write callback.
        //
        // The reservation id is consumed only inside the raw native completion
        // handler. A derived promise's species-constructed fulfillment must never
        // become routing authority for a commit or a cancel.
        async function sendStreamWrite(stream, state, chunk, encoding, byteLen) {
            const session = state.session;
            if (session === null || state.sid === 0) return h2DestroyedError();
            const sessionId = h2SessionStateOf(session).id;
            const streamId = state.sid;
            let rawReserve;
            try {
                rawReserve = host.http2StreamWriteReserve(sessionId, streamId, byteLen);
            } catch (error) {
                return error;
            }
            // Track ref state privately; the derived promise is never used for
            // routing.
            trackSessionOp(session, rawReserve);
            return new NativePromise((resolve) => {
                // Cancels the given reservation, but only for this session and
                // stream, then settles with `error`.
                const cancel = (reservationId, error) => {
                    let rawCancel;
                    try {
                        rawCancel = host.http2StreamWriteCancel(sessionId, streamId, reservationId);
                    } catch {
                        resolve(error);
                        return;
                    }
                    trackSessionOp(session, rawCancel);
                    continueNative(rawCancel, () => resolve(error), () => resolve(error));
                };
                continueNative(
                    rawReserve,
                    (reservationId) => {
                        if (!isPositiveSafeInteger(reservationId)) {
                            // A native reserve always reports a positive integer
                            // reservation id. Anything else must not be used to
                            // commit or cancel.
                            resolve(h2Error(
                                "ERR_HTTP2_STREAM_ERROR",
                                "HTTP/2 write reservation did not report a native reservation id",
                            ));
                            return;
                        }
                        let data;
                        try {
                            data = h2WriteBytes(chunk, encoding, byteLen);
                        } catch (error) {
                            // Encoding failed after admission: release the budget.
                            cancel(reservationId, error);
                            return;
                        }
                        if (stream.destroyed) {
                            cancel(reservationId, h2DestroyedError());
                            return;
                        }
                        let rawWrite;
                        try {
                            rawWrite = host.http2StreamWrite(sessionId, streamId, reservationId, data);
                        } catch (error) {
                            // Nothing was queued: release the reservation.
                            cancel(reservationId, error);
                            return;
                        }
                        trackSessionOp(session, rawWrite);
                        continueNative(
                            rawWrite,
                            () => {
                                stream._touch();
                                session._touch();
                                resolve(null);
                            },
                            (error) => resolve(error),
                        );
                    },
                    (error) => resolve(error),
                );
            });
        }

        // Replays writes that arrived before native attachment, in order, so a
        // later `end` op can never overtake an earlier data write.
        async function replayPendingWrites(stream, state, pending) {
            for (let i = 0; i < pending.length; i++) {
                const entry = pending[i];
                const error = await sendStreamWrite(stream, state, entry[0], entry[1], entry[2]);
                entry[3](error || undefined);
            }
        }

        // Module-private native attachment. The stream id is never writable by
        // same-isolate callers, so ops cannot be retargeted to another stream.
        function attachStream(stream, streamId) {
            const state = h2StreamStateOf(stream);
            const session = state.session;
            if (!numberIsInteger(streamId) || streamId <= 0) {
                // The native request op always reports a positive integer stream
                // id. A forged or truncated payload must not install one.
                stream.destroy(h2Error(
                    "ERR_HTTP2_STREAM_ERROR",
                    "HTTP/2 request did not report a native stream id",
                ));
                return;
            }
            if (stream.destroyed) {
                const code = state.closeCode === null ? 8 : state.closeCode;
                try {
                    ignoreRejection(trackSessionOp(session,
                        host.http2StreamClose(h2SessionStateOf(session).id, streamId, code),
                    ));
                } catch {}
                return;
            }
            state.sid = streamId;
            stream.id = streamId;
            state.attached = true;
            if (state.endStream && !stream.writableEnded && !stream.destroyed) {
                stream.end();
            }
            const pending = state.pendingWrites;
            state.pendingWrites = [];
            // Preserve write-before-end ordering: the native queue reserves
            // capacity, so a later end op could otherwise overtake a write.
            let chain = replayPendingWrites(stream, state, pending);
            if (!state.endStream && state.endRequested && typeof state.finalCallback === "function") {
                const finalCallback = state.finalCallback;
                state.finalCallback = null;
                chain = thenIntrinsic(
                    chain,
                    () => {
                        // A sync throw from the native call must reach the
                        // final callback, not reject the replay chain and
                        // strand the writable finish.
                        try {
                            return thenIntrinsic(
                                trackSessionOp(session,
                                    host.http2StreamEnd(h2SessionStateOf(session).id, streamId),
                                ),
                                () => finalCallback(),
                                (error) => finalCallback(error),
                            );
                        } catch (error) {
                            finalCallback(error);
                            return undefined;
                        }
                    },
                    (error) => finalCallback(error),
                );
            }
            ignoreRejection(chain);
            stream._startPump();
        }

        // ----- servers -------------------------------------------------------
        const serverStates = new makeWeakMap();
        const sessionPing = ClientHttp2Session.prototype.ping;
        const startStreamPump = ClientHttp2Stream.prototype._startPump;
        const pumpStream = ClientHttp2Stream.prototype._pumpLoop;

        function validateFileRange(offset, length, size) {
            if (!numberIsSafeInteger(offset) || offset < 0 || !numberIsSafeInteger(length) || length < 0) {
                throw h2Error(
                    "ERR_OUT_OF_RANGE",
                    "HTTP/2 file offset and length must be non-negative safe integers",
                    makeRangeError,
                );
            }
            if (offset > size || length > size - offset) {
                throw h2Error(
                    "ERR_OUT_OF_RANGE",
                    "HTTP/2 file offset/length exceeds the file size",
                    makeRangeError,
                );
            }
        }

        function responsePairs(headers, trailers = false) {
            const collector = { pairs: [], total: 0 };
            for (const original of objectKeys(headers)) {
                if (!trailers && original === ":status") continue;
                validateH2HeaderName(original);
                const name = original.toLowerCase();
                if (setHas(H2_FORBIDDEN_HEADERS, name) || name === "te") {
                    throw h2Error("ERR_HTTP2_INVALID_CONNECTION_HEADERS", "Connection-specific HTTP/2 response header");
                }
                if (trailers && (name === "content-length" || name === "host" || name === "trailer")) {
                    throw h2Error("ERR_HTTP2_INVALID_HEADER_VALUE", "Framing or routing header in HTTP/2 trailers");
                }
                const value = headers[original];
                for (const item of arrayIsArray(value) ? value : [value]) {
                    appendHeaderPair(collector, name, stringifyH2HeaderValue(name, item));
                }
            }
            return collector.pairs;
        }

        class ServerHttp2Stream extends Http2Stream {
            constructor() {
                super({ autoDestroy: true, allowHalfOpen: true, decodeStrings: false });
                h2StreamStateOf(this).server = true;
                this.once("finish", () => {
                    // Respect explicit pause and pull-mode readers.
                    if (this.readableFlowing === null && !h2StreamStateOf(this).readRequested) this.resume();
                });
            }

            get headersSent() {
                return h2StreamStateOf(this).responded === true;
            }

            respond(headers = {}, options = {}) {
                const state = h2StreamStateOf(this);
                if (this.destroyed || !state.session) throw h2DestroyedError();
                if (state.responded) throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                const suppliedStatus = ownOpt(headers, ":status");
                const status = suppliedStatus === undefined ? 200 : suppliedStatus;
                if (!numberIsInteger(status) || status < 200 || status > 599) {
                    throw h2Error("ERR_HTTP2_STATUS_INVALID", "HTTP/2 response status must be between 200 and 599");
                }
                const pairs = responsePairs(headers);
                const bodyless = state.method === "HEAD" || status === 204 || status === 205 || status === 304;
                const endStream = ownOpt(options, "endStream") === true || bodyless;
                host.http2ServerRespond(h2SessionStateOf(state.session).id, state.sid, status, pairs, endStream);
                state.responded = true;
                state.endStream = endStream;
                state.bodyless = bodyless;
                state.waitForTrailers = !endStream && ownOpt(options, "waitForTrailers") === true;
                this.sentHeaders = headersFromPairs(pairs);
                this.sentHeaders[":status"] = status;
                if (endStream && !this.writableEnded) this.end();
            }

            additionalHeaders(headers = {}, callback) {
                const cb = typeof callback === "function" ? callback : null;
                const state = h2StreamStateOf(this);
                if (this.destroyed || !state.session) throw h2DestroyedError();
                if (state.responded) {
                    throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                }
                const supplied = ownOpt(headers, ":status");
                const status = supplied === undefined ? 103 : supplied;
                if (!numberIsInteger(status) || status < 100 || status > 199 || status === 101) {
                    throw h2Error(
                        "ERR_HTTP2_STATUS_INVALID",
                        "Informational HTTP/2 responses use 100..=199 (101 is forbidden)",
                    );
                }
                const pairs = responsePairs(headers);
                const session = state.session;
                let op;
                try {
                    op = host.http2ServerInformational(
                        h2SessionStateOf(session).id, state.sid, status, pairs,
                    );
                } catch (error) {
                    // Mirror the rejected-op path below: report through the
                    // callback (or destroy) instead of throwing synchronously.
                    if (cb) cb(error);
                    else this.destroy(error);
                    return;
                }
                continueNative(trackSessionOp(session, op), () => {
                    this._touch?.();
                    session._touch?.();
                    if (cb) cb(null);
                }, (error) => {
                    if (cb) cb(error);
                    else this.destroy(error);
                });
            }

            _fileSource() {
                if (isBuiltinBlocked("node:fs") || fsMod === null) {
                    throw h2Error(
                        "ERR_ACCESS_DENIED",
                        "node:fs is blocked; HTTP/2 file-backed responses are unavailable",
                    );
                }
                return fsMod;
            }

            _fileError(opts, error) {
                const onError = ownOpt(opts, "onError");
                if (typeof onError === "function") {
                    try {
                        onError(error);
                        return;
                    } catch (listenerError) {
                        this.destroy(listenerError);
                        return;
                    }
                }
                this.destroy(error);
            }

            _respondWithSource(source, length, head, opts, bodyless) {
                try {
                    const state = h2StreamStateOf(this);
                    if (this.destroyed || !state.session) throw h2DestroyedError();
                    if (state.responded) {
                        throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                    }
                    this.respond(head, { endStream: bodyless });
                } catch (error) {
                    source.destroy();
                    this._fileError(opts, error);
                    return;
                }
                if (bodyless) {
                    source.destroy();
                    return this;
                }
                const abortSource = () => {
                    if (!source.destroyed) source.destroy();
                };
                this.once("close", abortSource);
                this.once("aborted", abortSource);
                const pump = source.pipe(this);
                source.once("error", (error) => {
                    abortSource();
                    this._fileError(opts, error);
                });
                pump.once("error", (error) => this.destroy(error));
                return this;
            }

            respondWithFile(path, headers = {}, options = {}) {
                if (typeof path !== "string") {
                    throw h2Error(
                        "ERR_INVALID_ARG_TYPE",
                        "The \"path\" argument must be a string",
                        makeTypeError,
                    );
                }
                const opts = options && typeof options === "object" ? options : {};
                const state = h2StreamStateOf(this);
                if (this.destroyed || !state.session) throw h2DestroyedError();
                if (state.responded) {
                    throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                }
                let fd = null;
                let fs = null;
                try {
                    fs = this._fileSource();
                    // Open once and fstat the opened descriptor. statSync() then
                    // createReadStream() was a symlink/FIFO TOCTOU window.
                    try {
                        fd = fs.openSync(path, "r");
                    } catch (openError) {
                        // Windows refuses to open a directory with "r" (EISDIR),
                        // whereas POSIX opens the descriptor and the fstat()/isFile()
                        // check below rejects it. Normalize so every platform reports
                        // the same ERR_HTTP2_INVALID_STREAM for a directory path.
                        if (openError !== null && typeof openError === "object" && openError.code === "EISDIR") {
                            throw h2Error(
                                "ERR_HTTP2_INVALID_STREAM",
                                "HTTP/2 respondWithFile requires a regular file",
                                makeTypeError,
                            );
                        }
                        throw openError;
                    }
                    const stat = fs.fstatSync(fd);
                    if (!stat.isFile()) {
                        throw h2Error(
                            "ERR_HTTP2_INVALID_STREAM",
                            "HTTP/2 respondWithFile requires a regular file",
                            makeTypeError,
                        );
                    }
                    const offset = ownOpt(opts, "offset") ?? 0;
                    const length = ownOpt(opts, "length") ?? (stat.size - offset);
                    validateFileRange(offset, length, stat.size);
                    const supplied = headers && typeof headers === "object" ? headers : {};
                    let hasLength = false;
                    for (const name of objectKeys(supplied)) {
                        if (name.toLowerCase() === "content-length") hasLength = true;
                    }
                    const head = hasLength
                        ? supplied
                        : { ...supplied, "content-length": String(length) };
                    const statCheck = ownOpt(opts, "statCheck");
                    if (typeof statCheck === "function" && statCheck(stat, head) === false) {
                        try { fs.closeSync(fd); } catch {}
                        fd = null;
                        this.close(8);
                        return;
                    }
                    const bodyless = state.method === "HEAD" || length === 0;
                    if (bodyless) {
                        this.respond(head, { endStream: true });
                        try { fs.closeSync(fd); } catch {}
                        fd = null;
                        return;
                    }
                    const source = fs.createReadStream(null, {
                        fd,
                        start: offset,
                        end: offset + length - 1,
                        autoClose: true,
                    });
                    fd = null; // ownership moved to the ReadStream
                    this._respondWithSource(source, length, head, opts, false);
                } catch (error) {
                    if (fd !== null) {
                        try { fs.closeSync(fd); } catch {}
                    }
                    if (typeof ownOpt(opts, "onError") === "function") {
                        this._fileError(opts, error);
                    } else {
                        throw error;
                    }
                }
            }

            respondWithFD(fd, headers = {}, options = {}) {
                if (!numberIsInteger(fd) || fd < 0) {
                    throw h2Error(
                        "ERR_INVALID_ARG_TYPE",
                        "The \"fd\" argument must be a non-negative integer",
                        makeTypeError,
                    );
                }
                const opts = options && typeof options === "object" ? options : {};
                const state = h2StreamStateOf(this);
                if (this.destroyed || !state.session) throw h2DestroyedError();
                if (state.responded) {
                    throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                }
                const autoClose = ownOpt(opts, "autoClose") === true;
                let fs = null;
                try {
                    fs = this._fileSource();
                    const stat = fs.fstatSync(fd);
                    if (!stat.isFile()) {
                        throw h2Error(
                            "ERR_HTTP2_INVALID_STREAM",
                            "HTTP/2 respondWithFD requires a regular file descriptor",
                            makeTypeError,
                        );
                    }
                    const offset = ownOpt(opts, "offset") ?? 0;
                    const length = ownOpt(opts, "length") ?? (stat.size - offset);
                    validateFileRange(offset, length, stat.size);
                    const supplied = headers && typeof headers === "object" ? headers : {};
                    let hasLength = false;
                    for (const name of objectKeys(supplied)) {
                        if (name.toLowerCase() === "content-length") hasLength = true;
                    }
                    const head = hasLength
                        ? supplied
                        : { ...supplied, "content-length": String(length) };
                    const statCheck = ownOpt(opts, "statCheck");
                    if (typeof statCheck === "function" && statCheck(stat, head) === false) {
                        if (autoClose) {
                            try { fs.closeSync(fd); } catch {}
                        }
                        this.close(8);
                        return;
                    }
                    const bodyless = state.method === "HEAD" || length === 0;
                    if (bodyless) {
                        this.respond(head, { endStream: true });
                        if (autoClose) {
                            try { fs.closeSync(fd); } catch {}
                        }
                        return;
                    }
                    const source = fs.createReadStream(null, {
                        fd,
                        start: offset,
                        end: offset + length - 1,
                        autoClose,
                    });
                    this._respondWithSource(source, length, head, opts, false);
                } catch (error) {
                    if (autoClose) {
                        try { fs.closeSync(fd); } catch {}
                    }
                    if (typeof ownOpt(opts, "onError") === "function") {
                        this._fileError(opts, error);
                    } else {
                        throw error;
                    }
                }
            }

            sendTrailers(headers = {}) {
                const state = h2StreamStateOf(this);
                if (state.trailersSent) throw h2Error("ERR_HTTP2_TRAILERS_ALREADY_SENT", "HTTP/2 trailers already sent");
                if (!state.trailersReady || this.destroyed) {
                    throw h2Error("ERR_HTTP2_TRAILERS_NOT_READY", "Wait for the wantTrailers event");
                }
                const pairs = responsePairs(headers, true);
                state.trailersSent = true;
                finishServerStream(this, pairs);
            }

            _write(chunk, encoding, callback) {
                const state = h2StreamStateOf(this);
                let length;
                try {
                    length = h2WriteByteLength(chunk, encoding);
                    if (!state.responded) this.respond();
                } catch (error) {
                    callback(error);
                    return;
                }
                if (state.bodyless) callback();
                else thenIntrinsic(
                    sendStreamWrite(this, state, chunk, encoding, length),
                    callback,
                    (error) => callback(error),
                );
            }

            _final(callback) {
                const state = h2StreamStateOf(this);
                try {
                    if (!state.responded) this.respond();
                } catch (error) {
                    callback(error);
                    return;
                }
                if (state.endStream) {
                    state.sendFinished = true;
                    callback();
                    return;
                }
                state.finalCallback = callback;
                if (state.waitForTrailers) {
                    state.trailersReady = true;
                    if (!this.emit("wantTrailers")) this.sendTrailers();
                } else finishServerStream(this, null);
            }

            _startPump() { return reflectApply(startStreamPump, this, []); }
            _pumpLoop() { return reflectApply(pumpStream, this, []); }
        }

        function finishServerStream(stream, trailers) {
            const state = h2StreamStateOf(stream);
            const session = state.session;
            const id = h2SessionStateOf(session).id;
            const done = (error) => {
                const cb = state.finalCallback;
                state.finalCallback = null;
                if (!error) state.sendFinished = true;
                if (cb) cb(error);
            };
            let op;
            try {
                op = trailers === null
                    ? host.http2StreamEnd(id, state.sid)
                    : host.http2ServerTrailers(id, state.sid, trailers);
            } catch (error) {
                // Report through the final callback (as a rejected op
                // would) instead of throwing out of `_final`/`sendTrailers`.
                done(error);
                return;
            }
            continueNative(trackSessionOp(session, op), () => done(), done);
        }

        function requireServerSessionTransport() {
            if (typeof host.http2ServerListen !== "function") {
                throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 server transport is unavailable");
            }
        }

        class ServerHttp2Session extends Http2Session {
            constructor() {
                requireServerSessionTransport();
                super();
            }

            get localSettings() { return copyNullProto(h2SessionStateOf(this).localSettings); }
            get remoteSettings() { return copyNullProto(h2SessionStateOf(this).remoteSettings); }

            ping(...args) {
                requireServerSessionTransport();
                return reflectApply(sessionPing, this, args);
            }

            ref() {
                requireServerSessionTransport();
                return super.ref();
            }

            unref() {
                requireServerSessionTransport();
                return super.unref();
            }

            setTimeout(msecs, callback) {
                requireServerSessionTransport();
                return super.setTimeout(msecs, callback);
            }

            settings(options, callback) {
                requireServerSessionTransport();
                const cb = typeof options === "function" ? options : callback;
                const opts = typeof options === "function" ? undefined : options;
                const state = h2SessionStateOf(this);
                const fail = (error) => {
                    if (typeof cb === "function") scheduleMicrotask(() => cb(error));
                    else throw error;
                };
                let settings;
                try {
                    settings = getUnpackedSettings(getPackedSettings(opts));
                    if (this.destroyed || !state.id) throw h2Error("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
                    if (opts && objectKeys(opts).some(name => opts[name] !== undefined && name !== "initialWindowSize")) {
                        throw h2Error("ERR_NOT_IMPLEMENTED", "Only initialWindowSize can be changed on a running HTTP/2 server session");
                    }
                    if (state.settingsPending) throw h2Error("ERR_HTTP2_SETTINGS_CANCEL", "A SETTINGS update is pending");
                } catch (error) {
                    fail(error);
                    return;
                }
                if (settings.initialWindowSize === undefined) {
                    if (typeof cb === "function") scheduleMicrotask(() => cb(null, this.localSettings, 0));
                    return;
                }
                const size = Math.min(settings.initialWindowSize, 65535);
                const started = dateNow();
                state.settingsPending = true;
                continueNative(trackSessionOp(this, host.http2ServerWindow(state.id, size)), () => {
                    state.settingsPending = false;
                    state.localSettings.initialWindowSize = size;
                    this._touch();
                    if (typeof cb === "function") cb(null, this.localSettings, dateNow() - started);
                }, (error) => {
                    state.settingsPending = false;
                    if (typeof cb === "function") cb(error);
                    else this.emit("error", error);
                });
            }

            goaway(code = 0, lastStreamID, opaqueData) {
                requireServerSessionTransport();
                if (lastStreamID !== undefined || opaqueData !== undefined) {
                    throw h2Error("ERR_NOT_IMPLEMENTED", "Custom GOAWAY last-stream IDs and data are not supported");
                }
                if (!numberIsInteger(code) || code < 0 || code > 0xffffffff) {
                    throw h2Error("ERR_OUT_OF_RANGE", "GOAWAY code must be an unsigned 32-bit integer");
                }
                const state = h2SessionStateOf(this);
                if (this.closed || this.destroyed) return;
                this.closed = true;
                try {
                    ignoreRejection(trackSessionOp(this, host.http2ServerGoaway(state.id, code)));
                } catch {}
            }

            close(callback) {
                requireServerSessionTransport();
                if (typeof callback === "function") {
                    if (this.destroyed) scheduleMicrotask(callback);
                    else this.once("close", callback);
                }
                if (this.closed || this.destroyed) return;
                this.closed = true;
                const state = h2SessionStateOf(this);
                // A sync throw must still finish the session so the
                // registered close callback fires.
                try {
                    continueNative(trackSessionOp(this, host.http2SessionClose(state.id)),
                        () => finishServerSession(this), () => finishServerSession(this));
                } catch {
                    finishServerSession(this);
                }
            }

            destroy(error) {
                requireServerSessionTransport();
                if (this.destroyed) return;
                const state = h2SessionStateOf(this);
                if (state.id) {
                    try {
                        ignoreRejection(trackSessionOp(this, host.http2SessionDestroy(state.id)));
                    } catch {}
                }
                try {
                    if (error) this.emit("error", error);
                } finally {
                    finishServerSession(this);
                }
            }
        }

        function pumpServerSession(server, session) {
            if (session.destroyed) return;
            const state = h2SessionStateOf(session);
            continueNative(trackSessionOp(session, host.http2SessionNext(state.id)), (event) => {
                if (session.destroyed) return;
                if (event === null || event.type === "close") {
                    finishServerSession(session);
                    return;
                }
                session._touch();
                try {
                    if (event.type === "stream") {
                        state.remoteSettings.maxConcurrentStreams = event.peerMaxConcurrentStreams;
                        emitServerStream(server, session, event);
                    } else if (event.type === "goaway") {
                        session.emit("goaway", event.code, event.lastStreamId, null);
                    } else if (event.type === "error") {
                        reportServerSessionError(server, session, h2Error(event.code, event.message));
                    }
                } finally {
                    pumpServerSession(server, session);
                }
            }, (error) => {
                if (!session.destroyed) {
                    try {
                        if (!server.listening && error.code === "ERR_HTTP2_SESSION_ERROR") return;
                        reportServerSessionError(server, session, error);
                    } finally {
                        finishServerSession(session);
                    }
                }
            });
        }

        function reportServerSessionError(server, session, error) {
            if (session.listenerCount("error")) session.emit("error", error);
            else server.emit("sessionError", error, session);
        }

        function finishServerSession(session) {
            if (session.destroyed) return;
            const state = h2SessionStateOf(session);
            forEachSetValue(state.streams, (stream) => {
                if (!stream.destroyed) {
                    h2StreamStateOf(stream).nativeClosed = true;
                    if (!stream.readableEnded) stream.aborted = true;
                    stream.destroy();
                }
            });
            session._emitClose(false);
        }

        function emitServerStream(server, session, event) {
            if (!isPositiveSafeInteger(event.id)) return;
            const sessionState = h2SessionStateOf(session);
            const headers = headersFromPairs(event.headers);
            const stream = new ServerHttp2Stream();
            const state = h2StreamStateOf(stream);
            state.session = session;
            state.sid = event.id;
            state.method = headers[":method"];
            stream.id = event.id;
            stream.headers = headers;
            setAdd(sessionState.streams, stream);
            continueNative(trackSessionOp(session,
                host.http2ServerStreamTerminal(sessionState.id, state.sid),
            ), (event) => {
                if (event !== null) destroyFromPeer(stream, state, event);
            }, (error) => {
                if (stream.destroyed) return;
                // Driver-exit cancellation of the terminal waiter is session
                // teardown, not a stream failure: destroy silently (as
                // `finishServerSession` does) instead of emitting an
                // `"error"` the server handler may not be listening for.
                const code = error && error.code;
                if (session.destroyed || code === "ERR_HTTP2_STREAM_CANCEL"
                    || code === "ERR_HTTP2_INVALID_SESSION") {
                    if (!stream.readableEnded) stream.aborted = true;
                    stream.destroy();
                } else {
                    stream.destroy(error);
                }
            });
            try {
                session.emit("stream", stream, headers, event.flags);
                server.emit("stream", stream, headers, event.flags);
                if (server.listenerCount("request") && !stream.destroyed) {
                    server.emit("request", new Http2ServerRequest(stream, headers, event.headers),
                        new Http2ServerResponse(stream));
                }
            } finally {
                stream._startPump();
            }
        }

        const http2ServerClass = (Parent) => class extends Parent {
            constructor(options, requestListener) {
                super();
                const opts = options && typeof options === "object" ? options : {};
                const listener = typeof options === "function" ? options : requestListener;
                wmSet(serverStates, this, {
                    options: opts, secure: false, phase: "idle", id: 0, address: null,
                    ref: true, pending: new makeSet(), sessions: new makeSet(), sockets: new makeMap(),
                });
                this.timeout = 120000;
                this.keepAliveTimeout = 5000;
                if (typeof listener === "function") this.on("request", listener);
            }

            get listening() { return wmGet(serverStates, this).phase === "listening"; }

            listen(...args) {
                if (typeof host.http2ServerListen !== "function") {
                    throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 server transport is unavailable");
                }
                const state = wmGet(serverStates, this);
                if (state.phase !== "idle") throw h2Error("ERR_SERVER_ALREADY_LISTEN", "HTTP/2 server is already listening");
                const [target, hostname] = args;
                const opts = target && typeof target === "object" ? target : null;
                if (opts && ownOpt(opts, "path") !== undefined) {
                    throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 listen requires a TCP port");
                }
                const port = Number((opts ? ownOpt(opts, "port") : typeof target === "function" ? 0 : target) ?? 0);
                if (!numberIsInteger(port) || port < 0 || port > 65535) {
                    throw h2Error("ERR_SOCKET_BAD_PORT", "Port must be between 0 and 65535");
                }
                const bindHost = opts ? ownOpt(opts, "host") : typeof hostname === "string" ? hostname : undefined;
                const cb = args.find(arg => typeof arg === "function");
                const settings = getUnpackedSettings(getPackedSettings(ownOpt(state.options, "settings")));
                const tls = state.secure ? state.options : null;
                const op = host.http2ServerListen(bindHost ?? "0.0.0.0", port, settings,
                    tls, state.secure && ownOpt(tls, "allowHTTP1") === true);
                state.phase = "binding";
                continueNative(trackServerOp(state, op), (info) => {
                    state.id = info.id;
                    state.settings = info.settings;
                    if (state.phase === "closing") {
                        closeServer(this, state);
                        return;
                    }
                    state.address = info.address;
                    state.phase = "listening";
                    if (cb) this.once("listening", cb);
                    try {
                        this.emit("listening");
                    } finally {
                        if (!state.ref) setServerRef(this, false);
                        pumpServer(this, state);
                    }
                }, (error) => {
                    if (state.phase === "closing") finishServerClose(this, state);
                    else state.phase = "idle";
                    this.emit("error", error);
                });
                return this;
            }

            address() {
                const address = wmGet(serverStates, this).address;
                return address && { ...address };
            }

            close(callback) {
                const state = wmGet(serverStates, this);
                if (state.phase === "idle") {
                    if (typeof callback === "function") {
                        scheduleMicrotask(() => callback(h2Error("ERR_SERVER_NOT_RUNNING", "HTTP/2 server is not running")));
                    }
                    return this;
                }
                if (typeof callback === "function") this.once("close", callback);
                if (state.phase === "closing") return this;
                state.phase = "closing";
                state.address = null;
                if (state.id) closeServer(this, state);
                return this;
            }

            setTimeout(msecs = 120000, callback) {
                const timeout = Number(msecs);
                if (!Number.isFinite(timeout) || timeout < 0 || timeout > 0x7fffffff) {
                    throw h2Error("ERR_OUT_OF_RANGE", "Invalid HTTP/2 timeout");
                }
                this.timeout = timeout;
                if (typeof callback === "function") this.on("timeout", callback);
                const state = wmGet(serverStates, this);
                forEachSetValue(state.sessions, (session) => session.setTimeout(timeout));
                const touches = bootMapValueList(state.sockets);
                for (let i = 0; i < touches.length; i++) touches[i]();
                return this;
            }

            ref() { return setServerRef(this, true); }
            unref() { return setServerRef(this, false); }
        };

        class Http2Server extends http2ServerClass(netMod.Server) {}

        class Http2SecureServer extends http2ServerClass(tlsMod.Server) {
            constructor(options, requestListener) {
                super(options, requestListener);
                wmGet(serverStates, this).secure = true;
            }
        }

        function trackServerOp(state, promise) {
            setAdd(state.pending, promise);
            if (!state.ref) unrefOpPromise(promise);
            const done = () => setDelete(state.pending, promise);
            continueNative(promise, done, done);
            return promise;
        }

        function setServerRef(server, ref) {
            const state = wmGet(serverStates, server);
            state.ref = ref;
            if (state.id !== 0 && typeof host.http2ServerSetRef === "function") {
                if (ref) host.http2ServerSetRef(state.id);
                else host.http2ServerSetUnref(state.id);
            }
            forEachSetValue(state.pending, (promise) => {
                if (ref) refOpPromise(promise);
                else unrefOpPromise(promise);
            });
            forEachSetValue(state.sessions, (session) => setSessionRef(session, ref));
            return server;
        }

        function pumpServer(server, state) {
            if (state.phase !== "listening") return;
            const id = state.id;
            continueNative(trackServerOp(state, host.http2ServerNext(id)), (event) => {
                if (state.phase !== "listening" || state.id !== id) {
                    if (event?.type === "http1") host.tlsClose(event.id);
                    return;
                }
                if (event === null) {
                    server.close();
                    return;
                }
                try {
                    if (event.type === "session") {
                        const info = event.info;
                        if (!isPositiveSafeInteger(info.id)) return;
                        const session = new ServerHttp2Session();
                        const native = h2SessionStateOf(session);
                        native.id = info.id;
                        native.localSettings = { ...state.settings };
                        native.remoteSettings = {};
                        session.encrypted = info.encrypted;
                        session.alpnProtocol = info.alpnProtocol;
                        session.protocol = info.protocol;
                        session.socket = createSessionSocket(session, info);
                        setAdd(state.sessions, session);
                        session.once("close", () => setDelete(state.sessions, session));
                        setSessionRef(session, state.ref);
                        session.on("timeout", () => {
                            if (server.listenerCount("timeout")) server.emit("timeout", session);
                            else if (session.listenerCount("timeout") === 1) session.destroy();
                        });
                        session.setTimeout(server.timeout);
                        try {
                            server.emit("session", session);
                        } finally {
                            pumpServerSession(server, session);
                        }
                    } else if (event.type === "http1") {
                        attachHttp1Fallback(server, state, event.id);
                    } else if (event.type === "error") {
                        const error = h2Error(event.code, event.message);
                        if (event.fatal) {
                            server.close();
                            server.emit("error", error);
                        } else server.emit(event.tls ? "tlsClientError" : "sessionError", error, null);
                    }
                } finally {
                    pumpServer(server, state);
                }
            }, (error) => {
                if (state.phase !== "listening" || state.id !== id) return;
                try {
                    server.emit("error", error);
                } finally {
                    pumpServer(server, state);
                }
            });
        }

        function attachHttp1Fallback(server, state, id) {
            const socket = makeTlsSocketFromId(id);
            if (ownOpt(state.options, "requestCert") && !socket.getPeerCertificate()?.fingerprint256) {
                socket.authorized = false;
                socket.authorizationError = "UNABLE_TO_VERIFY_LEAF_SIGNATURE";
            }
            let timer = null;
            const touch = () => {
                if (timer !== null) timersMod.clearTimeout(timer);
                timer = null;
                if (server.timeout > 0 && !socket.destroyed) {
                    timer = timersMod.setTimeout(() => socket.destroy(), server.timeout);
                    timer.unref();
                }
            };
            state.sockets.set(socket, touch);
            socket.on("data", touch);
            socket.once("close", () => {
                if (timer !== null) timersMod.clearTimeout(timer);
                state.sockets.delete(socket);
            });
            touch();
            try {
                attachHttpConnection(server, socket);
                server.emit("secureConnection", socket);
                socket._startReadLoop();
            } catch (error) {
                socket.destroy();
                server.emit("clientError", error, socket);
            }
        }

        function closeServer(server, state) {
            const close = host.http2ServerClose(state.id);
            continueNative(trackServerOp(state, close),
                () => finishServerClose(server, state),
                (error) => finishServerClose(server, state, error));
            forEachSetValue(state.sessions, (session) => session.destroy());
            const sockets = bootMapKeyList(state.sockets);
            for (let i = 0; i < sockets.length; i++) sockets[i].destroy();
        }

        function finishServerClose(server, state, error) {
            state.phase = "idle";
            state.id = 0;
            server.emit("close", error);
        }

        class Http2ServerRequest extends Readable {
            constructor(stream, headers = objectCreate(null), pairs = []) {
                super();
                this.stream = stream;
                this.socket = stream?.session?.socket;
                this.aborted = false;
                this.complete = false;
                this.httpVersion = "2.0";
                this.httpVersionMajor = 2;
                this.httpVersionMinor = 0;
                this.headers = headers;
                this.trailers = objectCreate(null);
                this.rawTrailers = [];
                this.rawHeaders = flattenHeaderPairs(pairs);
                this.method = headers[":method"];
                this.url = headers[":path"];
                this.authority = headers[":authority"];
                this.scheme = headers[":scheme"];
                if (!stream) return;
                stream.on("trailers", (value) => {
                    this.trailers = value;
                    this.rawTrailers = stream.rawTrailers ? stream.rawTrailers.slice() : [];
                });
                stream.once("end", () => {
                    this.complete = true;
                    this.push(null);
                });
                stream.once("close", () => {
                    if (this.complete || this.destroyed) return;
                    this.aborted = true;
                    this.emit("aborted");
                    this.destroy();
                });
            }

            _read() {
                if (!this._readingBody) {
                    this._readingBody = true;
                    this.stream?.on("readable", () => this._pullBody());
                }
                this._pullBody();
            }

            _pullBody() {
                while (!this.destroyed && this.stream && this.readableLength < this.readableHighWaterMark) {
                    const chunk = this.stream.read();
                    if (chunk === null || !this.push(chunk)) return;
                }
            }

            [Symbol.asyncIterator]() { return iterateBody(this); }

            pause() {
                this.stream?.pause();
                return super.pause();
            }

            _destroy(error, callback) {
                if (!this.complete && this.stream && !this.stream.destroyed) this.stream.destroy();
                callback(error);
            }
        }

        class Http2ServerResponse extends Writable {
            #headers = objectCreate(null);
            #trailers = objectCreate(null);

            constructor(stream) {
                super({ decodeStrings: false });
                this.stream = stream;
                this.socket = stream?.session?.socket;
                this.statusCode = 200;
                this.statusMessage = undefined;
                this.sendDate = true;
                if (stream) {
                    stream.once("wantTrailers", () => stream.sendTrailers(this.#trailers));
                    stream.once("error", (error) => {
                        this.destroy(this.listenerCount("error") ? error : undefined);
                    });
                    stream.once("close", () => {
                        if (!this.writableFinished) this.destroy();
                    });
                }
            }

            get headersSent() { return this.stream?.headersSent === true; }

            setHeader(name, value) {
                if (this.headersSent) throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                validateH2HeaderName(name);
                const key = name.toLowerCase();
                const next = { ...this.#headers, [key]: value };
                responsePairs(next);
                this.#headers = next;
                return this;
            }

            appendHeader(name, value) {
                if (this.headersSent) throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                validateH2HeaderName(name);
                const key = name.toLowerCase();
                const current = ownOpt(this.#headers, key);
                let next;
                if (current === undefined) next = value;
                else if (arrayIsArray(current)) next = [...current, value];
                else next = [current, value];
                const headers = { ...this.#headers, [key]: next };
                responsePairs(headers);
                this.#headers = headers;
                return this;
            }

            setTrailer(name, value) {
                const streamState = this.stream ? h2StreamStateOf(this.stream) : null;
                if (this.writableEnded || streamState?.trailersSent === true) {
                    throw h2Error(
                        "ERR_HTTP2_TRAILERS_ALREADY_SENT",
                        "HTTP/2 trailers have already been sent",
                    );
                }
                const headers = objectCreate(null);
                for (const key of objectKeys(this.#trailers)) {
                    defineDataProp(headers, key, this.#trailers[key]);
                }
                if (name && typeof name === "object") {
                    for (const key of objectKeys(name)) {
                        defineDataProp(headers, key.toLowerCase(), name[key]);
                    }
                } else {
                    defineDataProp(headers, String(name).toLowerCase(), value);
                }
                responsePairs(headers, true);
                this.#trailers = headers;
                return this;
            }

            flushHeaders() {
                if (!this.headersSent) this.writeHead(this.statusCode);
                return this;
            }

            writeContinue() {
                this.stream.additionalHeaders({ ":status": 100 });
                return this;
            }

            writeEarlyHints(hints, callback) {
                const headers = { ":status": 103, ...(hints && typeof hints === "object" ? hints : {}) };
                this.stream.additionalHeaders(headers, callback);
                return this;
            }

            writeInformation(headers = {}) {
                this.stream.additionalHeaders(headers);
                return this;
            }

            getHeader(name) { return ownOpt(this.#headers, String(name).toLowerCase()); }

            removeHeader(name) {
                if (this.headersSent) throw h2Error("ERR_HTTP2_HEADERS_SENT", "Response headers already sent");
                delete this.#headers[String(name).toLowerCase()];
            }

            writeHead(statusCode, statusMessage, headers) {
                let message = statusMessage;
                let extra = headers;
                if (statusMessage && typeof statusMessage === "object") {
                    extra = statusMessage;
                    message = undefined;
                }
                const head = { ...this.#headers, ":status": statusCode };
                if (this.sendDate !== false && ownOpt(head, "date") === undefined) {
                    defineDataProp(head, "date", new Date().toUTCString());
                }
                for (const name of objectKeys(extra ?? {})) {
                    validateH2HeaderName(name);
                    defineDataProp(head, name.toLowerCase(), extra[name]);
                }
                this.stream.respond(head, { waitForTrailers: true });
                this.statusCode = statusCode;
                this.statusMessage = message;
                return this;
            }

            addTrailers(headers) {
                this.setTrailer(headers);
            }

            _write(chunk, encoding, callback) {
                try {
                    if (!this.headersSent) this.writeHead(this.statusCode);
                    if (h2StreamStateOf(this.stream).bodyless) callback();
                    else this.stream.write(chunk, encoding, callback);
                } catch (error) {
                    callback(error);
                }
            }

            _final(callback) {
                try {
                    if (!this.headersSent) this.writeHead(this.statusCode);
                    this.stream.end(callback);
                } catch (error) {
                    callback(error);
                }
            }

            _destroy(error, callback) {
                if (!this.writableFinished && this.stream && !this.stream.destroyed) this.stream.destroy();
                callback(error);
            }
        }

        function createServer(options, requestListener) {
            if (host.hasHttp2Surface === true && typeof host.http2Connect !== "function") {
                throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 server transport is unavailable");
            }
            return new Http2Server(options, requestListener);
        }

        function createSecureServer(options, requestListener) {
            if (host.hasHttp2Surface === true && typeof host.http2Connect !== "function") {
                throw h2Error("ERR_NOT_IMPLEMENTED", "HTTP/2 server transport is unavailable");
            }
            return new Http2SecureServer(options, requestListener);
        }

        function connect(authority, options, listener) {
            let opts = options;
            let cb = listener;
            if (typeof options === "function") {
                cb = options;
                opts = undefined;
            }
            const session = new ClientHttp2Session(authority, opts);
            if (typeof cb === "function") session.once("connect", cb);
            return session;
        }

        function performServerHandshake() {
            throw h2Error(
                "ERR_NOT_IMPLEMENTED",
                "node:http2 performServerHandshake() is not implemented in this build",
            );
        }

        http2Mod = Object.freeze({
            connect,
            constants: h2Constants,
            createServer,
            createSecureServer,
            getDefaultSettings,
            getPackedSettings,
            getUnpackedSettings,
            performServerHandshake,
            sensitiveHeaders: H2_SENSITIVE_HEADERS,
            Http2Session,
            ClientHttp2Session,
            ServerHttp2Session,
            Http2Stream,
            ClientHttp2Stream,
            ServerHttp2Stream,
            Http2Server,
            Http2SecureServer,
            Http2ServerRequest,
            Http2ServerResponse,
        });
    }
