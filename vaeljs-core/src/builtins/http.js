// The `vael:http` built-in module factory, evaluated inside `vael.js` only when
// the `vael-http` Cargo feature is enabled.
function createVaelHttp(deps) {
    "use strict";

    const ops = deps.ops;
    const opDefaultMaxBodyBytes = ops.op_vael_http_default_max_body_bytes;
    const opRandomId = ops.op_vael_http_random_id;
    const opRouterCreate = ops.op_vael_http_router_create;
    const opRouterAdd = ops.op_vael_http_router_add;
    const opRouterMatch = ops.op_vael_http_router_match;
    const opRouterClose = ops.op_vael_http_router_close;
    const opStaticOpen = ops.op_vael_http_static_open;
    const opStaticClose = ops.op_vael_http_static_close;
    const opStaticResolve = ops.op_vael_http_static_resolve;
    const opParseCookies = ops.op_vael_http_parse_cookies;
    const opFormatSetCookie = ops.op_vael_http_format_set_cookie;
    const opValidateHeader = ops.op_vael_http_validate_header;
    const opEncodeUtf8 = ops.op_vael_http_encode_utf8;
    const opDecodeUtf8 = ops.op_vael_http_decode_utf8;
    const opParseQuery = ops.op_vael_http_parse_query;
    const opListen = ops.op_vael_http_listen;
    const opNextRequest = ops.op_vael_http_next_request;
    const opTakeRequest = ops.op_vael_http_take_request;
    const opRespond = ops.op_vael_http_respond;
    const opClose = ops.op_vael_http_close;
    const opStopAccept = ops.op_vael_http_stop_accept;
    const opDrain = ops.op_vael_http_drain;
    const opAbortRequest = ops.op_vael_http_abort_request;
    const opIsDisconnected = ops.op_vael_http_is_disconnected;
    const opWaitDisconnect = ops.op_vael_http_wait_disconnect;
    const opCancelDisconnectWait = ops.op_vael_http_cancel_disconnect_wait;
    const opMonotonicMs = ops.op_vael_http_monotonic_ms;

    // Intrinsics are captured from the bootstrap bag (`vaelEnv`, built when
    // the vael.js shim evaluated, before any user code ran) rather than by
    // reading realm globals when this factory first runs on `import`. The
    // `builtins.rs` http entry passes `intrinsics`, `primordials`, and the
    // individually captured helpers through `deps`; the global fallbacks
    // below only engage for a bag that lacks a field entirely.
    const intrinsics = deps.intrinsics || {};
    const primordials = deps.primordials || {};
    const fnCall =
        deps.functionCall || intrinsics.fnCall || Function.prototype.call;
    const makeError = deps.makeError || deps.Error || intrinsics.NativeError || Error;
    const makeTypeError =
        deps.makeTypeError || deps.TypeError || intrinsics.NativeTypeError || TypeError;
    const makeRangeError =
        deps.makeRangeError || deps.RangeError || intrinsics.NativeRangeError || RangeError;
    // Captured at bootstrap (never a lazy realm-global read at import).
    const makeURIError = deps.URIError || intrinsics.NativeURIError || makeTypeError;
    const makeString = deps.String || intrinsics.toNativeString || String;
    const makeNumber = deps.Number || intrinsics.toNativeNumber || Number;
    const dateNow =
        primordials.dateNow ||
        (intrinsics.NativeDate && intrinsics.NativeDate.now
            ? fnCall.bind(intrinsics.NativeDate.now)
            : Date.now);
    // Monotonic clock for shutdown deadlines: the native
    // `op_vael_http_monotonic_ms` (Instant-based) when available, so
    // `deadlineAt`/`remainingMs` can never jump backward with wall time.
    const monotonicNow =
        typeof opMonotonicMs === "function" ? () => opMonotonicMs() : dateNow;
    const makeUint8Array =
        deps.makeUint8Array || deps.Uint8Array || intrinsics.Uint8Array || Uint8Array;
    const freeze =
        deps.freeze || primordials.objectFreeze || intrinsics.freeze || Object.freeze;
    // Captured at bootstrap, never read from mutable realm globals at
    // first import: a user-replaced `globalThis.Response` cannot change
    // what http accepts. Sources, in order: the sealed post-install
    // bootstrap carrier (captured after web globals install, before user
    // code), then the frozen vael.js shim intrinsics.
    const httpBoot = deps.httpBootstrap || null;
    const WebResponse =
        (httpBoot && httpBoot.Response) ||
        (deps.WebResponse !== undefined && deps.WebResponse !== null
            ? deps.WebResponse
            : intrinsics.httpResponseCtor || null);
    const httpReadableStreamCtor =
        (httpBoot && httpBoot.ReadableStream) || intrinsics.httpReadableStreamCtor || null;
    const httpResponseStatusGet =
        (httpBoot && httpBoot.responseStatusGet) || intrinsics.httpResponseStatusGet || null;
    const httpResponseHeadersGet =
        (httpBoot && httpBoot.responseHeadersGet) || intrinsics.httpResponseHeadersGet || null;
    const httpResponseBodyGet =
        (httpBoot && httpBoot.responseBodyGet) || intrinsics.httpResponseBodyGet || null;
    const httpResponseArrayBufferFn =
        (httpBoot && httpBoot.responseArrayBuffer) || intrinsics.httpResponseArrayBuffer || null;
    const httpHeadersGetFn =
        (httpBoot && httpBoot.headersGet) || intrinsics.httpHeadersGet || null;
    const httpHeadersForEachFn =
        (httpBoot && httpBoot.headersForEach) || intrinsics.httpHeadersForEach || null;
    const httpReadableStreamGetReaderFn =
        (httpBoot && httpBoot.readableStreamGetReader) ||
        intrinsics.httpReadableStreamGetReader ||
        null;
    // Pristine `ReadableStream.prototype.cancel`, captured at
    // bootstrap like the getReader above: cancelling a genuine
    // streaming body must never consult a mutable instance
    // `stream.cancel` that guest code may have shadowed.
    const httpReadableStreamCancelFn =
        (httpBoot && httpBoot.readableStreamCancel) ||
        intrinsics.httpReadableStreamCancel ||
        null;
    const httpReaderReadFn =
        (httpBoot && httpBoot.readerRead) || intrinsics.httpReaderRead || null;
    const httpReaderCancelFn =
        (httpBoot && httpBoot.readerCancel) || intrinsics.httpReaderCancel || null;
    const httpReaderReleaseLockFn =
        (httpBoot && httpBoot.readerReleaseLock) || intrinsics.httpReaderReleaseLock || null;
    const httpArrayBufferByteLengthGet =
        (httpBoot && httpBoot.arrayBufferByteLengthGet) ||
        intrinsics.httpArrayBufferByteLengthGet ||
        null;
    const typedArrayBufferGet = intrinsics.typedArrayBufferOf || null;
    const typedArrayByteOffsetGet = intrinsics.typedArrayByteOffsetOf || null;
    // Captured `%TypedArray%.prototype` `buffer`/`byteOffset` getters:
    // reading them through the prototype accessors (instead of
    // `out.buffer`/`out.byteOffset`, which consult tamperable instance /
    // prototype getters) is what the trim path below relies on.
    function typedArrayBufferOf(out) {
        return typedArrayBufferGet ? typedArrayBufferGet(out) : out.buffer;
    }
    function typedArrayByteOffsetOf(out) {
        return typedArrayByteOffsetGet ? typedArrayByteOffsetGet(out) : out.byteOffset;
    }
    const httpIsWebResponse =
        (httpBoot && httpBoot.isWebResponse) || null;
    // Private bootstrap inspection (web_fetch.js internals): reports a
    // genuine Web Response's body shape WITHOUT the `body` getter
    // cloning buffered bytes. Absent for foreign Response
    // implementations, where the bounded streaming path below is used.
    // It arrives ONLY as a private factory argument (the bootstrap
    // slot in the frozen intrinsics bag, filled from the private
    // `__vaelWebGlobals` bag during web-globals installation): it is
    // never on `globalThis` and never on the
    // `globalThis.__vaelHttpBootstrap` carrier object, at any point.
    const httpInspectWebResponseBody =
        (typeof deps.inspectWebResponseBody === "function"
            ? deps.inspectWebResponseBody
            : null) ||
        (intrinsics.httpInspectSlot
            && typeof intrinsics.httpInspectSlot.inspectWebResponseBody === "function"
            ? intrinsics.httpInspectSlot.inspectWebResponseBody
            : null);

    // Genuine `Response` brand check: the bootstrap-captured
    // `isWebResponse` (backed by the captured `status` getter) or that
    // getter directly — never mutable `instanceof`, which would invoke a
    // tamperable `[Symbol.hasInstance]` at handler time.
    function isWebResponseBrand(value) {
        if (httpIsWebResponse) {
            return !!httpIsWebResponse(value);
        }
        if (
            httpResponseStatusGet &&
            value !== null &&
            (typeof value === "object" || typeof value === "function")
        ) {
            try {
                httpResponseStatusGet(value);
                return true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function responseStatusOf(res) {
        return httpResponseStatusGet ? httpResponseStatusGet(res) : res.status;
    }
    function responseHeadersOf(res) {
        return httpResponseHeadersGet ? httpResponseHeadersGet(res) : res.headers;
    }
    function responseBodyOf(res) {
        return httpResponseBodyGet ? httpResponseBodyGet(res) : res.body;
    }
    function headersGetOf(headers, name) {
        if (httpHeadersGetFn) {
            try {
                return httpHeadersGetFn(headers, name);
            } catch {
                // Fall through to the instance method for non-genuine headers.
            }
        }
        return headers.get(name);
    }
    function headersForEachOf(headers, callback) {
        if (httpHeadersForEachFn) {
            try {
                return httpHeadersForEachFn(headers, callback);
            } catch {
                // Fall through to the instance method for non-genuine headers.
            }
        }
        return headers.forEach(callback);
    }
    function streamGetReaderOf(body) {
        if (httpReadableStreamGetReaderFn) {
            try {
                return httpReadableStreamGetReaderFn(body);
            } catch {
                // Fall through to the instance method for non-genuine bodies.
            }
        }
        return body.getReader();
    }
    function readerReadOf(reader) {
        if (httpReaderReadFn) {
            try {
                return httpReaderReadFn(reader);
            } catch {
                // Fall through to the instance method for non-genuine readers.
            }
        }
        return reader.read();
    }
    function readerCancelOf(reader) {
        if (httpReaderCancelFn) {
            try {
                return httpReaderCancelFn(reader);
            } catch {
                // Fall through to the instance method for non-genuine readers.
            }
        }
        return reader.cancel();
    }
    function readerReleaseLockOf(reader) {
        if (httpReaderReleaseLockFn) {
            try {
                httpReaderReleaseLockFn(reader);
                return;
            } catch {
                // Fall through to the instance method for non-genuine readers.
            }
        }
        if (typeof reader.releaseLock === "function") {
            reader.releaseLock();
        }
    }
    function arrayBufferByteLengthOf(buffer) {
        if (httpArrayBufferByteLengthGet) {
            return httpArrayBufferByteLengthGet(buffer);
        }
        return buffer.byteLength;
    }
    function responseArrayBufferOf(res) {
        if (httpResponseArrayBufferFn) {
            try {
                return httpResponseArrayBufferFn(res);
            } catch {
                // Fall through to the instance method for non-genuine responses.
            }
        }
        return res.arrayBuffer();
    }
    const defineProperty =
        deps.defineProperty ||
        primordials.objectDefineProperty ||
        intrinsics.defineProperty ||
        Object.defineProperty;
    const getOwnPropertyDescriptor =
        deps.Object && deps.Object.getOwnPropertyDescriptor
            ? deps.Object.getOwnPropertyDescriptor
            : primordials.objectGetOwnPropertyDescriptor ||
              intrinsics.getOwnPropertyDescriptor ||
              Object.getOwnPropertyDescriptor;
    const getPrototypeOf =
        deps.Object && deps.Object.getPrototypeOf
            ? deps.Object.getPrototypeOf
            : primordials.objectGetPrototypeOf ||
              intrinsics.getPrototypeOf ||
              Object.getPrototypeOf;
    const hasOwn =
        deps.Object && deps.Object.hasOwn
            ? deps.Object.hasOwn
            : primordials.hasOwn || intrinsics.hasOwn || Object.hasOwn;
    const objectEntries =
        deps.Object && deps.Object.entries ? deps.Object.entries : Object.entries;
    const objectCreate =
        deps.Object && deps.Object.create
            ? deps.Object.create
            : primordials.objectCreate || intrinsics.create || Object.create;
    const arrayIsArray =
        primordials.arrayIsArray || intrinsics.arrayIsArray || Array.isArray;
    const arrayFrom = primordials.arrayFrom || Array.from;
    const isInteger =
        primordials.numberIsInteger || intrinsics.isInteger || Number.isInteger;
    const isSafeInteger =
        primordials.numberIsSafeInteger ||
        intrinsics.isSafeInteger ||
        Number.isSafeInteger;
    const makePromise = deps.Promise || primordials.Promise || Promise;
    const promiseResolve =
        primordials.promiseResolve || fnCall.bind(makePromise.resolve);
    const promiseThen =
        deps.promiseThen || primordials.promiseThen || fnCall.bind(makePromise.prototype.then);
    const jsonStringify =
        (deps.JSON && deps.JSON.stringify) || primordials.jsonStringify || JSON.stringify;
    const jsonParse = (deps.JSON && deps.JSON.parse) || primordials.jsonParse || JSON.parse;
    const stringToLowerCase =
        deps.stringToLowerCase ||
        primordials.stringToLowerCase ||
        intrinsics.lower ||
        fnCall.bind(String.prototype.toLowerCase);
    const stringToUpperCase =
        primordials.stringToUpperCase ||
        intrinsics.strToUpperCase ||
        fnCall.bind(String.prototype.toUpperCase);
    const stringTrim =
        primordials.stringTrim || intrinsics.trim || fnCall.bind(String.prototype.trim);
    const stringSlice =
        primordials.stringSlice || intrinsics.slice || fnCall.bind(String.prototype.slice);
    const stringSplit =
        primordials.stringSplit || intrinsics.split || fnCall.bind(String.prototype.split);
    const stringIndexOf =
        primordials.stringIndexOf ||
        intrinsics.indexOf ||
        fnCall.bind(String.prototype.indexOf);
    const stringIncludes =
        primordials.stringIncludes ||
        intrinsics.includes ||
        fnCall.bind(String.prototype.includes);
    const stringStartsWith =
        primordials.stringStartsWith ||
        intrinsics.startsWith ||
        fnCall.bind(String.prototype.startsWith);
    const stringEndsWith =
        primordials.stringEndsWith ||
        intrinsics.endsWith ||
        fnCall.bind(String.prototype.endsWith);
    const stringCharCodeAt =
        primordials.stringCharCodeAt ||
        intrinsics.charCodeAt ||
        fnCall.bind(String.prototype.charCodeAt);

    // Exact UTF-8 byte length of a JS string (surrogate pairs count 4;
    // lone surrogates count 3, matching their encoded replacement width),
    // used to enforce the 64 KiB aggregate header cap BEFORE any
    // per-header native copies.
    function utf8ByteLength(str) {
        let total = 0;
        for (let i = 0; i < str.length; i += 1) {
            const code = stringCharCodeAt(str, i);
            if (code < 0x80) {
                total += 1;
            } else if (code < 0x800) {
                total += 2;
            } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
                const next = stringCharCodeAt(str, i + 1);
                if (next >= 0xdc00 && next <= 0xdfff) {
                    total += 4;
                    i += 1;
                } else {
                    total += 3;
                }
            } else {
                total += 3;
            }
        }
        return total;
    }
    function headerBytesLimitError() {
        const err = new makeRangeError("response header bytes exceed limit");
        defineOwn(err, "code", "VAEL_HTTP_LIMIT", true);
        return err;
    }
    const numberToString =
        primordials.numberToString ||
        intrinsics.numberToString ||
        fnCall.bind(Number.prototype.toString);
    const arrayJoin =
        primordials.arrayJoin || intrinsics.joinArray || fnCall.bind(Array.prototype.join);
    const mathMax = primordials.mathMax || intrinsics.mathMax || Math.max;
    const mathCeil = intrinsics.mathCeil || Math.ceil;
    const symbolIterator =
        intrinsics.symbolIterator ||
        (deps.Symbol && deps.Symbol.iterator) ||
        Symbol.iterator;
    const symbolToStringTag =
        intrinsics.symbolToStringTag ||
        (deps.Symbol && deps.Symbol.toStringTag) ||
        Symbol.toStringTag;
    const symbolDispose =
        primordials.symbolDispose || (deps.Symbol && deps.Symbol.dispose) || Symbol.dispose;
    const symbolAsyncDispose =
        primordials.symbolAsyncDispose ||
        (deps.Symbol && deps.Symbol.asyncDispose) ||
        Symbol.asyncDispose;
    const httpConsole =
        deps.console && typeof deps.console.log === "function"
            ? deps.console.log
            : typeof console === "object" && console !== null && typeof console.log === "function"
              ? console.log
              : function () {};
    const consoleInfo =
        deps.console && typeof deps.console.info === "function" ? deps.console.info : httpConsole;
    const consoleError =
        deps.console && typeof deps.console.error === "function" ? deps.console.error : httpConsole;

    const typedArrayProto =
        primordials.uint8ArrayProto ||
        intrinsics.typedArrayPrototype ||
        getPrototypeOf(makeUint8Array.prototype);
    const typedArraySet =
        deps.typedArraySet || fnCall.bind(makeUint8Array.prototype.set);
    const typedArrayIndexOf =
        deps.typedArrayIndexOf || fnCall.bind(typedArrayProto.indexOf);
    const typedArrayToStringTag =
        deps.typedArrayToStringTag ||
        fnCall.bind(getOwnPropertyDescriptor(typedArrayProto, symbolToStringTag).get);
    const typedArrayByteLength =
        deps.typedArrayByteLength ||
        fnCall.bind(getOwnPropertyDescriptor(typedArrayProto, "byteLength").get);
    const typedArraySubarray =
        intrinsics.typedArraySubarrayOf || fnCall.bind(typedArrayProto.subarray);
    const uint8Slice = deps.uint8Slice || fnCall.bind(makeUint8Array.prototype.slice);

    const makeSet = deps.Set || intrinsics.NativeSet || Set;
    // `Set.prototype` methods captured eagerly at bootstrap (primordials /
    // intrinsics uncurried before user code ran) — never bound lazily from
    // the mutable realm `Set.prototype` at first import.
    const setHas = primordials.setHas || intrinsics.setHas || null;
    const setAdd = primordials.setAdd || intrinsics.setAdd || null;
    const setDelete = primordials.setDelete || intrinsics.setDelete || null;
    const setClear = primordials.setClear || intrinsics.setClear || null;
    const setSize = intrinsics.setSizeGet || primordials.setSizeGet || null;
    const setValues = intrinsics.setValues || primordials.setValues || null;
    const setForEach = primordials.setForEach || intrinsics.setForEach || null;
    // Snapshot a Set via the captured primordial `Set.prototype.forEach`
    // (never `Array.from(set.values())`, which consults the mutable
    // `%SetIteratorPrototype%.next`).
    function snapshotSet(set) {
        const out = [];
        let idx = 0;
        if (setForEach !== null) {
            // Setter-safe append: define each index as an own data
            // property so a hostile `Array.prototype[i]` setter (or getter
            // on read-back) can never intercept, drop, or throw on the
            // snapshot — `server.close()` must invoke every hook cleanly.
            setForEach(set, (item) => {
                defineProperty(out, idx, {
                    __proto__: null,
                    value: item,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
                idx += 1;
            });
        }
        return out;
    }

    const makeWeakMap = deps.WeakMap || WeakMap;
    const weakMapGet =
        deps.weakMapGet || fnCall.bind(makeWeakMap.prototype.get);
    const weakMapSet =
        deps.weakMapSet || fnCall.bind(makeWeakMap.prototype.set);
    const weakMapHas =
        deps.weakMapHas || fnCall.bind(makeWeakMap.prototype.has);
    const weakMapDelete =
        (primordials && primordials.weakMapDelete) ||
        fnCall.bind(makeWeakMap.prototype.delete);
    const makeWeakSet = deps.WeakSet || intrinsics.WeakSet || WeakSet;
    const weakSetHas =
        deps.weakSetHas || fnCall.bind(makeWeakSet.prototype.has);
    const weakSetAdd =
        deps.weakSetAdd || fnCall.bind(makeWeakSet.prototype.add);
    const weakSetDelete =
        deps.weakSetDelete || fnCall.bind(makeWeakSet.prototype.delete);

    // Private brand for client-disconnect errors thrown by this module:
    // membership in this WeakSet (never public `err.message` text, which
    // user code can forge) is what `isClientDisconnect` and `recover()`
    // trust.
    const clientDisconnectErrors = new makeWeakSet();
    function brandedClientDisconnect(message) {
        const err = makeRangeError(message);
        try {
            weakSetAdd(clientDisconnectErrors, err);
        } catch {
            // Branding is best-effort; the native check still applies.
        }
        return err;
    }
    function isBrandedClientDisconnect(err) {
        try {
            return (
                err !== null &&
                (typeof err === "object" || typeof err === "function") &&
                weakSetHas(clientDisconnectErrors, err)
            );
        } catch {
            return false;
        }
    }

    const makeSymbol = deps.Symbol || intrinsics.Symbol || Symbol;
    const makeFinalizationRegistry =
        deps.FinalizationRegistry !== undefined &&
        typeof deps.FinalizationRegistry === "function"
            ? deps.FinalizationRegistry
            : typeof FinalizationRegistry === "function"
              ? FinalizationRegistry
              : null;
    const finalizationRegister =
        makeFinalizationRegistry !== null
            ? deps.registryRegister ||
              fnCall.bind(makeFinalizationRegistry.prototype.register)
            : null;
    const finalizationUnregister =
        makeFinalizationRegistry !== null
            ? deps.registryUnregister ||
              fnCall.bind(makeFinalizationRegistry.prototype.unregister)
            : null;
    // Timers are captured at bootstrap (frozen vaelEnv/intrinsics), never
    // read from `globalThis.setTimeout`/`clearTimeout` at first import.
    const setTimer =
        (httpBoot && httpBoot.setTimeoutFn) ||
        (deps.setTimeoutFn !== undefined && deps.setTimeoutFn !== null
            ? deps.setTimeoutFn
            : intrinsics.httpSetTimeoutFn || null);
    const clearTimer =
        (httpBoot && httpBoot.clearTimeoutFn) ||
        (deps.clearTimeoutFn !== undefined && deps.clearTimeoutFn !== null
            ? deps.clearTimeoutFn
            : intrinsics.httpClearTimeoutFn || null);

    // Percent-encode exactly like `encodeURIComponent`, but computed from
    // captured intrinsics so a replaced global cannot change http behavior.
    const HEX_DIGITS = "0123456789ABCDEF";
    function encodeURIComponentFn(value) {
        const str = makeString(value);
        let out = "";
        for (let i = 0; i < str.length; i += 1) {
            const code = stringCharCodeAt(str, i);
            const unreserved =
                (code >= 65 && code <= 90) ||
                (code >= 97 && code <= 122) ||
                (code >= 48 && code <= 57) ||
                code === 45 ||
                code === 95 ||
                code === 46 ||
                code === 33 ||
                code === 126 ||
                code === 42 ||
                code === 39 ||
                code === 40 ||
                code === 41;
            if (unreserved) {
                out += stringSlice(str, i, i + 1);
                continue;
            }
            let cp;
            if (code >= 0xd800 && code <= 0xdbff) {
                if (i + 1 >= str.length) {
                    throw new makeURIError("URI malformed");
                }
                const next = stringCharCodeAt(str, i + 1);
                if (next < 0xdc00 || next > 0xdfff) {
                    throw new makeURIError("URI malformed");
                }
                cp = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
                i += 1;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                throw new makeURIError("URI malformed");
            } else {
                cp = code;
            }
            let bytes;
            if (cp < 0x80) {
                bytes = [cp];
            } else if (cp < 0x800) {
                bytes = [0xc0 | (cp >> 6), 0x80 | (cp & 0x3f)];
            } else if (cp < 0x10000) {
                bytes = [0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f)];
            } else {
                bytes = [
                    0xf0 | (cp >> 18),
                    0x80 | ((cp >> 12) & 0x3f),
                    0x80 | ((cp >> 6) & 0x3f),
                    0x80 | (cp & 0x3f),
                ];
            }
            for (let b = 0; b < bytes.length; b += 1) {
                const byte = bytes[b];
                out += "%" + stringSlice(HEX_DIGITS, byte >> 4, (byte >> 4) + 1) + stringSlice(HEX_DIGITS, byte & 15, (byte & 15) + 1);
            }
        }
        return out;
    }

    const HTTP_RESPONSE_TOKEN = makeSymbol("vael.http.HttpResponse");

    const responseState = new makeWeakMap();
    const requestState = new makeWeakMap();
    const contextLimits = new makeWeakMap();
    // Per-server shutdown hooks keyed by request ctx, so an in-flight
    // Web `Response` body read can race the owning server's `close()`.
    const contextShutdowns = new makeWeakMap();
    // Request method keyed by ctx, so Web `Response` normalization can
    // apply the RFC 9110 §8.6 rule that HEAD (and 304) may carry the
    // representation's Content-Length with no message body.
    const contextRequestMethods = new makeWeakMap();
    // Native request rid keyed by ctx, so a streaming Web `Response`
    // read for a live server request can race client disconnect
    // (via `op_vael_http_wait_disconnect`) alongside the shutdown
    // hooks and the write/read timeout.
    const contextRequestRids = new makeWeakMap();
    const taskReqIds = new makeWeakMap();
    const muxState = new makeWeakMap();
    const routerFinalizers =
        makeFinalizationRegistry !== null
            ? new makeFinalizationRegistry((held) => {
                  if (!held) return;
                  if (held.routerRid !== null && held.routerRid !== undefined) {
                      try {
                          opRouterClose(held.routerRid);
                      } catch {
                          // Already closed.
                      }
                  }
                  if (held.staticRoots) {
                      for (let i = 0; i < held.staticRoots.length; i += 1) {
                          const rid = held.staticRoots[i];
                          if (rid !== null && rid !== undefined) {
                              try {
                                  opStaticClose(rid);
                              } catch {
                                  // Already closed.
                              }
                          }
                      }
                  }
              })
            : null;
    const serverFinalizers =
        makeFinalizationRegistry !== null
            ? new makeFinalizationRegistry((rid) => {
                  try {
                      opClose(rid);
                  } catch {
                      // Already closed.
                  }
              })
            : null;

    const DEFAULT_MAX_BODY_BYTES = opDefaultMaxBodyBytes();
    const DEFAULT_RESPONSE_BUDGET_BYTES = 64 * 1024 * 1024;
    // Hard cap on chunks retained while draining one Web `Response` stream,
    // in addition to the byte limit.
    const MAX_WEB_RESPONSE_CHUNKS = 65536;
    // Hard cap on TOTAL `reader.read()` iterations (including zero-length
    // chunks) and on empty reads, so an infinite stream of empty chunks
    // can never stall a dispatch indefinitely.
    const MAX_WEB_RESPONSE_READS = 65536;
    const MAX_EMPTY_READS = 1024;
    // Aggregate cap on bytes buffered for in-flight Web `Response` drains.
    // Charged for the live growable buffer capacity (peak bytes, including
    // growth copies) and released when the drain finishes, bounding
    // concurrent buffering against the server budget.
    const WEB_RESPONSE_BUFFER_BUDGET_BYTES = DEFAULT_RESPONSE_BUDGET_BYTES;
    let webResponseBufferedBytes = 0;
    // Monotonic waiter IDs for cancellable native disconnect waits
    // (one per Web `Response` body drain; see `readWebResponseBytes`).
    let nextDisconnectWaiterId = 1;
    const WEB_RESPONSE_CANCEL_TIMEOUT_MS = 100;

    // Completed Web `Response` drains stay CHARGED against the
    // shared buffer budget from materialization until native
    // handoff (or `ServeMux.fetch()` return), so concurrent async
    // middleware cannot hold uncharged buffered responses in flight.
    // The charge record lives on the SHARED drained `Uint8Array`
    // itself — every `HttpResponse` wrapper built from those bytes
    // (clones included) references the same record, so no wrapper
    // can steal the charge from another, prematurely release it by
    // being collected, or leak it by retaining a moved token. It is
    // released explicitly (`released` flag, exactly once) at
    // terminal handoff/error paths, with a FinalizationRegistry
    // backstop registered once on the shared buffer — never moved
    // across clones — if every wrapper is dropped on a throw path
    // instead. Records never reference any owning response, so
    // finalizer held values cannot keep one alive.
    const responseBufferCharges = new makeWeakMap();
    const chargedBodyBytes = new makeWeakMap();
    // Charge records currently registered with the finalizer backstop.
    // A record is strictly `{ bytes, released }` and serves as BOTH the
    // held value and its own unregister token, with ZERO references to
    // the target `bodyBytes` (or any HttpResponse): a held value that
    // strongly referenced the target would keep the target reachable
    // from the registry itself and it could never be collected.
    const registeredChargeRecords = new makeWeakSet();
    const responseChargeFinalizer =
        makeFinalizationRegistry !== null
            ? new makeFinalizationRegistry((record) => {
                  try {
                      weakSetDelete(registeredChargeRecords, record);
                  } catch {
                      // Best-effort bookkeeping.
                  }
                  if (record && !record.released) {
                      record.released = true;
                      webResponseBufferedBytes -= record.bytes;
                  }
              })
            : null;

    function transferResponseBufferCharge(res, bodyBytes) {
        const record = weakMapGet(chargedBodyBytes, bodyBytes);
        if (!record || record.released) return;
        // Every wrapper over these bytes shares the one record;
        // handing off ANY wrapper releases it deterministically at
        // the terminal handoff, and collecting any single wrapper
        // (e.g. a temporary `.withHeader()` clone) releases nothing.
        weakMapSet(responseBufferCharges, res, record);
        if (
            !weakSetHas(registeredChargeRecords, record) &&
            responseChargeFinalizer !== null &&
            finalizationRegister !== null
        ) {
            try {
                // Backstop target is the shared buffer itself,
                // registered once and never moved on transfer: it
                // fires only when the bytes (and thus every wrapper
                // over them) are unreachable. The record is its own
                // unregister token and holds no reference to the
                // target, so the registry can never keep it alive.
                finalizationRegister(responseChargeFinalizer, bodyBytes, record, record);
                weakSetAdd(registeredChargeRecords, record);
            } catch {
                // GC backstop unavailable; explicit release paths
                // still cover every terminal handoff/error exit.
            }
        }
    }

    function releaseResponseBufferCharge(res) {
        if (res === null || (typeof res !== "object" && typeof res !== "function")) return;
        const record = weakMapGet(responseBufferCharges, res);
        if (!record || record.released) return;
        record.released = true;
        webResponseBufferedBytes -= record.bytes;
        weakMapDelete(responseBufferCharges, res);
        // The `chargedBodyBytes` WeakMap entry needs no explicit
        // delete here: the record no longer references the buffer
        // (by design), and a released record is inert if a later
        // transfer lookup finds it.
        if (
            responseChargeFinalizer !== null &&
            finalizationUnregister !== null &&
            weakSetHas(registeredChargeRecords, record)
        ) {
            try {
                finalizationUnregister(responseChargeFinalizer, record);
                weakSetDelete(registeredChargeRecords, record);
            } catch {
                // Best-effort unregister; `released` guards re-entry.
            }
        }
    }

    function releaseChargedBodyBytes(bodyBytes) {
        const record =
            bodyBytes && typeof bodyBytes === "object"
                ? weakMapGet(chargedBodyBytes, bodyBytes)
                : undefined;
        if (!record || record.released) return;
        record.released = true;
        webResponseBufferedBytes -= record.bytes;
        weakMapDelete(chargedBodyBytes, bodyBytes);
        if (
            responseChargeFinalizer !== null &&
            finalizationUnregister !== null &&
            weakSetHas(registeredChargeRecords, record)
        ) {
            try {
                finalizationUnregister(responseChargeFinalizer, record);
                weakSetDelete(registeredChargeRecords, record);
            } catch {
                // Best-effort unregister; `released` guards re-entry.
            }
        }
    }

    function ownField(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    function defineOwn(target, key, value, enumerable = true) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable: true,
            enumerable,
            configurable: true,
        });
    }

    function appendOwn(arr, value) {
        defineOwn(arr, arr.length, value, true);
    }

    function assertGenuineUint8Array(value, message) {
        let tag;
        try {
            tag = typedArrayToStringTag(value);
        } catch {
            throw new makeTypeError(message);
        }
        if (tag !== "Uint8Array") {
            throw new makeTypeError(message);
        }
        // Validates attached & in-bounds (including ResizableArrayBuffer views) in O(1).
        typedArrayIndexOf(value, 0, 1 / 0);
    }

    function copyBytes(bytes) {
        assertGenuineUint8Array(bytes, "value must be a Uint8Array");
        const len = typedArrayByteLength(bytes);
        const copy = new makeUint8Array(len);
        typedArraySet(copy, bytes);
        return copy;
    }

    function throwFailure(result) {
        let err;
        if (result.name === "TypeError") {
            err = new makeTypeError(result.message);
        } else if (result.name === "RangeError") {
            err = new makeRangeError(result.message);
        } else {
            err = new makeError(result.message);
            if (result.name) {
                defineOwn(err, "name", result.name, false);
            }
        }
        if (result.code !== undefined) {
            defineOwn(err, "code", result.code, true);
        }
        throw err;
    }

    function unwrap(result) {
        if (!result || result.ok !== true) {
            throwFailure(result || { name: "Error", message: "HTTP host operation failed" });
        }
        return result;
    }

    function encodeUtf8(str) {
        return unwrap(opEncodeUtf8(str)).bytes;
    }

    function decodeUtf8(bytes) {
        return unwrap(opDecodeUtf8(bytes)).text;
    }

    function validateHeader(name, value) {
        unwrap(opValidateHeader(name, value));
    }

    function buildSafeRecord(pairs) {
        const record = objectCreate(null);
        for (let i = 0; i < pairs.length; i++) {
            const pair = pairs[i];
            defineOwn(record, pair[0], pair[1], true);
        }
        return freeze(record);
    }

    function buildCollapsedHeadersRecord(pairs) {
        const record = objectCreate(null);
        for (let i = 0; i < pairs.length; i++) {
            const name = stringToLowerCase(pairs[i][0]);
            const val = pairs[i][1];
            if (name === "set-cookie") {
                // Set-Cookie is not comma-combinable. Keep the first collapsed
                // entry as a pointer to headerValues(); do not join with ", ".
                if (!hasOwn(record, name)) {
                    defineOwn(record, name, val, true);
                }
                continue;
            }
            if (hasOwn(record, name)) {
                const sep = name === "cookie" ? "; " : ", ";
                defineOwn(record, name, record[name] + sep + val, true);
            } else {
                defineOwn(record, name, val, true);
            }
        }
        return freeze(record);
    }

    function defaultStatusText(status) {
        switch (status) {
            case 400:
                return "Bad Request";
            case 401:
                return "Unauthorized";
            case 403:
                return "Forbidden";
            case 404:
                return "Not Found";
            case 405:
                return "Method Not Allowed";
            case 409:
                return "Conflict";
            case 413:
                return "Payload Too Large";
            case 422:
                return "Unprocessable Entity";
            case 429:
                return "Too Many Requests";
            case 500:
                return "Internal Server Error";
            case 502:
                return "Bad Gateway";
            case 503:
                return "Service Unavailable";
            default:
                return `HTTP ${status}`;
        }
    }

    class HttpError extends Error {
        constructor(status, message, code, details) {
            if (!isInteger(status) || status < 400 || status > 599) {
                throw new makeRangeError("HttpError status must be an integer between 400 and 599");
            }
            const msg = message !== undefined ? makeString(message) : defaultStatusText(status);
            super(msg);
            defineOwn(this, "name", "HttpError", false);
            defineOwn(this, "status", status, true);
            if (code !== undefined) {
                if (typeof code !== "string") {
                    throw new makeTypeError("HttpError code must be a string");
                }
                defineOwn(this, "code", code, true);
            }
            if (details !== undefined) {
                defineOwn(this, "details", details, true);
            }
        }
    }

    function httpError(status, message, code, details) {
        return new HttpError(status, message, code, details);
    }

    function badRequest(message = "Bad Request", code = "VAEL_HTTP_BAD_REQUEST") {
        return new HttpError(400, message, code);
    }

    function unauthorized(message = "Unauthorized", code = "VAEL_HTTP_UNAUTHORIZED") {
        return new HttpError(401, message, code);
    }

    function forbidden(message = "Forbidden", code = "VAEL_HTTP_FORBIDDEN") {
        return new HttpError(403, message, code);
    }

    function notFound(message = "Not Found", code = "VAEL_HTTP_NOT_FOUND") {
        return new HttpError(404, message, code);
    }

    function conflict(message = "Conflict", code = "VAEL_HTTP_CONFLICT") {
        return new HttpError(409, message, code);
    }

    function methodNotAllowed(allow, message = "Method Not Allowed") {
        const err = new HttpError(405, message, "VAEL_HTTP_METHOD_NOT_ALLOWED");
        if (allow !== undefined) {
            if (!arrayIsArray(allow)) {
                throw new makeTypeError("allow must be an array of HTTP method strings");
            }
            const cleaned = [];
            for (let i = 0; i < allow.length; i++) {
                const m = allow[i];
                if (typeof m !== "string" || m.length === 0) {
                    throw new makeTypeError("each entry in allow must be a non-empty string");
                }
                appendOwn(cleaned, m);
            }
            if (cleaned.length > 0) {
                const allowHeader = arrayJoin(cleaned, ", ");
                validateHeader("allow", allowHeader);
                const allowObj = objectCreate(null);
                defineOwn(allowObj, "allow", allowHeader, true);
                defineOwn(err, "headers", freeze(allowObj), true);
            }
        }
        return err;
    }

    class QueryParams {
        #entries;

        constructor(entries) {
            this.#entries = entries;
            freeze(this);
        }

        get size() {
            return this.#entries.length;
        }

        get(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("query parameter name must be a string");
            }
            for (let i = 0; i < this.#entries.length; i++) {
                if (this.#entries[i][0] === name) {
                    return this.#entries[i][1];
                }
            }
            return null;
        }

        getAll(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("query parameter name must be a string");
            }
            const out = [];
            for (let i = 0; i < this.#entries.length; i++) {
                if (this.#entries[i][0] === name) {
                    appendOwn(out, this.#entries[i][1]);
                }
            }
            return out;
        }

        has(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("query parameter name must be a string");
            }
            for (let i = 0; i < this.#entries.length; i++) {
                if (this.#entries[i][0] === name) {
                    return true;
                }
            }
            return false;
        }

        *keys() {
            for (let i = 0; i < this.#entries.length; i++) {
                yield this.#entries[i][0];
            }
        }

        *values() {
            for (let i = 0; i < this.#entries.length; i++) {
                yield this.#entries[i][1];
            }
        }

        *entries() {
            for (let i = 0; i < this.#entries.length; i++) {
                yield [this.#entries[i][0], this.#entries[i][1]];
            }
        }

        [symbolIterator]() {
            return this.entries();
        }

        forEach(callback) {
            if (typeof callback !== "function") {
                throw new makeTypeError("callback must be a function");
            }
            for (let i = 0; i < this.#entries.length; i++) {
                callback(this.#entries[i][1], this.#entries[i][0], this);
            }
        }

        toString() {
            const parts = [];
            for (let i = 0; i < this.#entries.length; i++) {
                const k = encodeURIComponentFn(this.#entries[i][0]);
                const v = encodeURIComponentFn(this.#entries[i][1]);
                appendOwn(parts, `${k}=${v}`);
            }
            return arrayJoin(parts, "&");
        }
    }

    function parseQueryString(rawQuery) {
        const result = opParseQuery(rawQuery);
        if (!result || result.ok !== true) {
            if (result && result.code === "VAEL_HTTP_LIMIT") {
                throw new HttpError(400, "query parameter count exceeds limit", "VAEL_HTTP_LIMIT");
            }
            throwFailure(result || { name: "Error", message: "query parse failed" });
        }
        return new QueryParams(result.params);
    }

    function splitUrlTarget(rawUrl) {
        const hashIdx = stringIndexOf(rawUrl, "#");
        const withoutHash = hashIdx >= 0 ? stringSlice(rawUrl, 0, hashIdx) : rawUrl;
        const qIdx = stringIndexOf(withoutHash, "?");
        if (qIdx >= 0) {
            return {
                path: stringSlice(withoutHash, 0, qIdx) || "/",
                rawQuery: stringSlice(withoutHash, qIdx + 1),
            };
        }
        return {
            path: withoutHash || "/",
            rawQuery: "",
        };
    }

    function parseCookies(header) {
        if (typeof header !== "string") {
            throw new makeTypeError("cookie header must be a string");
        }
        const res = unwrap(opParseCookies(header));
        return buildSafeRecord(res.cookies);
    }

    function formatSetCookie(cookie) {
        if (cookie === null || typeof cookie !== "object" || arrayIsArray(cookie)) {
            throw new makeTypeError("cookie options must be an object");
        }
        const res = unwrap(
            opFormatSetCookie(
                ownField(cookie, "name"),
                ownField(cookie, "value"),
                ownField(cookie, "path"),
                ownField(cookie, "domain"),
                ownField(cookie, "maxAge"),
                ownField(cookie, "httpOnly"),
                ownField(cookie, "secure"),
                ownField(cookie, "sameSite"),
            ),
        );
        return res.value;
    }

    function normalizeHeadersInput(headersInit) {
        const list = [];
        if (headersInit === undefined || headersInit === null) {
            return list;
        }
        // Aggregate exact UTF-8 byte length is checked BEFORE any
        // per-header native validation copies, matching the 64 KiB cap
        // the Rust respond op enforces (UTF-16 `.length` would undercount
        // multibyte characters).
        let totalHeaderBytes = 0;
        if (arrayIsArray(headersInit)) {
            for (let i = 0; i < headersInit.length; i++) {
                const entry = headersInit[i];
                if (!arrayIsArray(entry) || entry.length !== 2) {
                    throw new makeTypeError("header entry must be a [name, value] tuple");
                }
                const name = entry[0];
                const value = entry[1];
                if (typeof name !== "string" || typeof value !== "string") {
                    throw new makeTypeError("header name and value must be strings");
                }
                totalHeaderBytes += utf8ByteLength(name) + utf8ByteLength(value);
                if (totalHeaderBytes > 64 * 1024) {
                    throw headerBytesLimitError();
                }
                validateHeader(name, value);
                appendOwn(list, [stringToLowerCase(name), value]);
            }
            return list;
        }
        if (typeof headersInit === "object") {
            const entries = objectEntries(headersInit);
            for (let i = 0; i < entries.length; i++) {
                const name = entries[i][0];
                const value = entries[i][1];
                if (value === undefined) {
                    continue;
                }
                if (typeof value !== "string") {
                    throw new makeTypeError("header value must be a string");
                }
                totalHeaderBytes += utf8ByteLength(name) + utf8ByteLength(value);
                if (totalHeaderBytes > 64 * 1024) {
                    throw headerBytesLimitError();
                }
                validateHeader(name, value);
                appendOwn(list, [stringToLowerCase(name), value]);
            }
            return list;
        }
        throw new makeTypeError("headers must be a plain object or [name, value][] array");
    }

    class HttpResponse {
        #status;
        #headersList;
        #headersRecord;
        #bodyBytes;

        constructor(token, status, headersList, bodyBytes) {
            if (token !== HTTP_RESPONSE_TOKEN) {
                throw new makeTypeError("Illegal constructor");
            }
            // Pre-copy aggregate header byte cap at public construction
            // (same 64 KiB budget as the Rust respond op, whose first pass
            // enforces exact UTF-8 bytes): reject here, before any
            // Rust-side copy in the final respond op. Lengths are exact
            // UTF-8 byte counts, not UTF-16 code-unit counts.
            {
                let totalHeaderBytes = 0;
                for (let i = 0; i < headersList.length; i += 1) {
                    const pair = headersList[i];
                    totalHeaderBytes += utf8ByteLength(pair[0]) + utf8ByteLength(pair[1]);
                    if (totalHeaderBytes > 64 * 1024) {
                        throw headerBytesLimitError();
                    }
                }
            }
            this.#status = status;
            this.#headersList = headersList;
            this.#headersRecord = buildCollapsedHeadersRecord(headersList);
            this.#bodyBytes = bodyBytes;
            weakMapSet(responseState, this, {
                headersList,
                bodyBytes,
            });
            // Adopt any still-live Web `Response` drain charge held
            // by these exact bytes. The record stays on the shared
            // buffer (clones/`withHeader` builds reference the same
            // record), so this wrapper neither steals nor moves the
            // charge; it is released once, deterministically, when
            // a wrapper over the buffer reaches terminal handoff.
            transferResponseBufferCharge(this, bodyBytes);
            freeze(this);
        }

        get status() {
            return this.#status;
        }

        get headers() {
            return this.#headersRecord;
        }

        get body() {
            return copyBytes(this.#bodyBytes);
        }

        header(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            return hasOwn(this.#headersRecord, lower) ? this.#headersRecord[lower] : undefined;
        }

        headerValues(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            const out = [];
            for (let i = 0; i < this.#headersList.length; i++) {
                if (this.#headersList[i][0] === lower) {
                    appendOwn(out, this.#headersList[i][1]);
                }
            }
            return out;
        }

        bytes() {
            return copyBytes(this.#bodyBytes);
        }

        text() {
            return decodeUtf8(this.#bodyBytes);
        }

        json() {
            return jsonParse(this.text());
        }

        withHeader(name, value) {
            if (typeof name !== "string" || typeof value !== "string") {
                throw new makeTypeError("withHeader requires string name and value");
            }
            return cloneResponseWithExtraHeaders(this, [[name, value]]);
        }

        withHeaders(headers) {
            return cloneResponseWithExtraHeaders(this, normalizeHeadersInput(headers));
        }
    }

    // Freshly owned host bytes (static resolve, withHeader, withHeaders) must not
    // be copied again. `response()` still defensively copies caller-supplied views.
    function createInternalResponse(status, headersList, bodyBytes) {
        return new HttpResponse(HTTP_RESPONSE_TOKEN, status, headersList, bodyBytes);
    }

    function getResponseInternal(res) {
        const state = weakMapGet(responseState, res);
        if (!state) {
            throw new makeTypeError("handler must return an HttpResponse");
        }
        return state;
    }

    function cloneResponseWithExtraHeaders(res, extraPairs) {
        const state = weakMapGet(responseState, res);
        if (!state) {
            throw new makeTypeError("res must be an HttpResponse");
        }
        const merged = [];
        // Merged UTF-8 byte total is checked BEFORE any native
        // validation/copy of the new pairs (existing pairs were already
        // counted at construction; re-count the merged total here).
        let totalHeaderBytes = 0;
        for (let i = 0; i < state.headersList.length; i += 1) {
            totalHeaderBytes +=
                utf8ByteLength(state.headersList[i][0]) + utf8ByteLength(state.headersList[i][1]);
            defineOwn(merged, merged.length, state.headersList[i], true);
        }
        for (let i = 0; i < extraPairs.length; i++) {
            const rawName = extraPairs[i][0];
            const value = extraPairs[i][1];
            if (typeof rawName !== "string" || typeof value !== "string") {
                throw new makeTypeError("header name and value must be strings");
            }
            totalHeaderBytes += utf8ByteLength(rawName) + utf8ByteLength(value);
            if (totalHeaderBytes > 64 * 1024) {
                throw headerBytesLimitError();
            }
            validateHeader(rawName, value);
            const name = stringToLowerCase(rawName);
            appendOwn(merged, [name, value]);
        }
        return createInternalResponse(res.status, merged, state.bodyBytes);
    }

    function setHeaderIfAbsent(headersList, name, value) {
        const lower = stringToLowerCase(name);
        for (let i = 0; i < headersList.length; i++) {
            if (headersList[i][0] === lower) {
                return headersList;
            }
        }
        validateHeader(lower, value);
        const next = [];
        for (let i = 0; i < headersList.length; i += 1) {
            defineOwn(next, next.length, headersList[i], true);
        }
        defineOwn(next, next.length, [lower, value], true);
        return next;
    }

    function replaceOrAppendHeader(headersList, name, value) {
        const lower = stringToLowerCase(name);
        validateHeader(lower, value);
        const next = [];
        let replaced = false;
        for (let i = 0; i < headersList.length; i++) {
            if (headersList[i][0] === lower) {
                if (!replaced) {
                    appendOwn(next, [lower, value]);
                    replaced = true;
                }
            } else {
                appendOwn(next, headersList[i]);
            }
        }
        if (!replaced) {
            appendOwn(next, [lower, value]);
        }
        return next;
    }

    function ensureVaryOrigin(headersList) {
        const next = [];
        let found = false;
        for (let i = 0; i < headersList.length; i++) {
            const name = headersList[i][0];
            const val = headersList[i][1];
            if (name === "vary") {
                found = true;
                const tokens = stringSplit(val, ",");
                let hasOrigin = false;
                for (let j = 0; j < tokens.length; j++) {
                    const tok = stringToLowerCase(stringTrim(tokens[j]));
                    if (tok === "origin" || tok === "*") {
                        hasOrigin = true;
                        break;
                    }
                }
                appendOwn(next, [name, hasOrigin ? val : `${val}, Origin`]);
            } else {
                appendOwn(next, headersList[i]);
            }
        }
        if (!found) {
            appendOwn(next, ["vary", "Origin"]);
        }
        return next;
    }

    function response(body, init) {
        if (init !== undefined && (init === null || typeof init !== "object" || arrayIsArray(init))) {
            throw new makeTypeError("ResponseInit must be an object");
        }
        const statusOpt = init ? ownField(init, "status") : undefined;
        const status = statusOpt !== undefined ? statusOpt : 200;
        if (!isInteger(status) || status < 100 || status > 599) {
            throw new makeRangeError("response status must be an integer between 100 and 599");
        }
        if (status >= 100 && status <= 199) {
            throw new makeRangeError(
                "informational 1xx statuses cannot be used as a final response",
            );
        }
        const headersList = normalizeHeadersInput(init ? ownField(init, "headers") : undefined);
        let bodyBytes;
        if (body === undefined || body === null) {
            bodyBytes = new makeUint8Array(0);
        } else if (typeof body === "string") {
            bodyBytes = encodeUtf8(body);
        } else {
            bodyBytes = copyBytes(body);
        }
        if (
            (status === 204 || status === 205 || status === 304) &&
            typedArrayByteLength(bodyBytes) > 0
        ) {
            throw new makeRangeError("204, 205, and 304 responses must not include a body");
        }
        return new HttpResponse(HTTP_RESPONSE_TOKEN, status, headersList, bodyBytes);
    }

    function responseWithDefaultContentType(body, contentType, init) {
        const res = response(body, init);
        const state = getResponseInternal(res);
        const headersList = setHeaderIfAbsent(state.headersList, "content-type", contentType);
        return new HttpResponse(HTTP_RESPONSE_TOKEN, res.status, headersList, state.bodyBytes);
    }

    function json(data, init) {
        if (data === undefined) {
            throw new makeTypeError("json data is not JSON-serializable");
        }
        const serialized = jsonStringify(data);
        if (typeof serialized !== "string") {
            throw new makeTypeError("json data is not JSON-serializable");
        }
        return responseWithDefaultContentType(serialized, "application/json; charset=utf-8", init);
    }

    function html(body, init) {
        if (typeof body !== "string") {
            throw new makeTypeError("html body must be a string");
        }
        return responseWithDefaultContentType(body, "text/html; charset=utf-8", init);
    }

    function text(body, init) {
        if (typeof body !== "string") {
            throw new makeTypeError("text body must be a string");
        }
        return responseWithDefaultContentType(body, "text/plain; charset=utf-8", init);
    }

    function redirect(location, status = 302) {
        if (typeof location !== "string" || location.length === 0) {
            throw new makeTypeError("redirect location must be a non-empty string");
        }
        if (
            status !== 301 &&
            status !== 302 &&
            status !== 303 &&
            status !== 307 &&
            status !== 308
        ) {
            throw new makeRangeError("redirect status must be 301, 302, 303, 307, or 308");
        }
        validateHeader("location", location);
        return response(null, { status, headers: { location } });
    }

    function noContent(init) {
        if (init !== undefined && (init === null || typeof init !== "object" || arrayIsArray(init))) {
            throw new makeTypeError("ResponseInit must be an object");
        }
        const status = init && ownField(init, "status") !== undefined ? ownField(init, "status") : 204;
        if (status !== 204 && status !== 205 && status !== 304) {
            throw new makeRangeError("noContent status must be 204, 205, or 304");
        }
        return response(null, {
            headers: init ? ownField(init, "headers") : undefined,
            status,
        });
    }

    function setCookie(res, cookie) {
        const formatted = formatSetCookie(cookie);
        return cloneResponseWithExtraHeaders(res, [["set-cookie", formatted]]);
    }

    class HttpRequest {
        #bodyBytes;
        #query;
        #cookies;
        #rawHeaders;

        constructor(spec) {
            // defineOwn (Object.defineProperty) for every field write so a
            // setter planted on Object.prototype can never be triggered.
            defineOwn(this, "method", spec.method, true);
            defineOwn(this, "url", spec.url, true);
            defineOwn(this, "path", spec.path, true);
            this.#query = spec.query;
            defineOwn(this, "headers", spec.headersRecord, true);
            defineOwn(this, "params", spec.paramsRecord, true);
            this.#cookies = spec.cookiesRecord;
            this.#bodyBytes = spec.bodyBytes;
            const rawHeaders = spec.rawHeaders || [];
            this.#rawHeaders = rawHeaders;
            defineOwn(this, "remoteAddr", spec.remoteAddr, true);
            weakMapSet(requestState, this, {
                bodyBytes: spec.bodyBytes,
                rawHeaders,
                requestRid:
                    typeof spec.requestRid === "number" ? spec.requestRid : -1,
            });
            freeze(this);
        }

        get query() {
            return this.#query;
        }

        get cookies() {
            return this.#cookies;
        }

        header(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            return hasOwn(this.headers, lower) ? this.headers[lower] : undefined;
        }

        headerValues(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("header name must be a string");
            }
            const lower = stringToLowerCase(name);
            const out = [];
            const pairs = this.#rawHeaders;
            for (let i = 0; i < pairs.length; i += 1) {
                if (stringToLowerCase(pairs[i][0]) === lower) {
                    defineOwn(out, out.length, pairs[i][1], true);
                }
            }
            return out;
        }

        param(name) {
            if (typeof name !== "string") {
                throw new makeTypeError("param name must be a string");
            }
            return hasOwn(this.params, name) ? this.params[name] : undefined;
        }

        bodyBytes() {
            return copyBytes(this.#bodyBytes);
        }

        async text() {
            const res = opDecodeUtf8(this.#bodyBytes);
            if (!res || res.ok !== true) {
                throw badRequest("invalid UTF-8 request body", "VAEL_HTTP_INVALID_BODY");
            }
            return res.text;
        }

        async json() {
            const bodyText = await this.text();
            try {
                return jsonParse(bodyText);
            } catch {
                throw badRequest("invalid JSON request body", "VAEL_HTTP_INVALID_JSON");
            }
        }

        async form() {
            const bodyText = await this.text();
            return parseQueryString(bodyText);
        }
    }

    function buildHttpRequest(raw, paramsPairs, requestRid = -1) {
        const headersRecord = buildCollapsedHeadersRecord(raw.headers);
        const paramsRecord = buildSafeRecord(paramsPairs || []);
        let cookiesRecord = freeze(objectCreate(null));
        if (hasOwn(headersRecord, "cookie")) {
            const parsed = opParseCookies(headersRecord.cookie);
            if (parsed && parsed.ok === true) {
                cookiesRecord = buildSafeRecord(parsed.cookies);
            }
        }
        const split = splitUrlTarget(raw.url);
        const query = parseQueryString(split.rawQuery);
        return new HttpRequest({
            method: stringToUpperCase(raw.method),
            url: raw.url,
            path: raw.path || split.path,
            query,
            headersRecord,
            paramsRecord,
            cookiesRecord,
            bodyBytes: raw.body,
            rawHeaders: raw.headers || [],
            remoteAddr: raw.remoteAddr,
            requestRid,
        });
    }

    function errorToResponse(err, req) {
        const rawStatus = ownField(err, "status");
        const status = isInteger(rawStatus) && rawStatus >= 100 && rawStatus <= 599 ? rawStatus : 500;
        const msg = makeString(ownField(err, "message") ?? defaultStatusText(status));
        const code = ownField(err, "code");
        const details = ownField(err, "details");
        const errHeaders = ownField(err, "headers");

        const accept = req && typeof req.header === "function" ? req.header("accept") || "" : "";
        const wantsJson = stringIncludes(stringToLowerCase(accept), "application/json");
        const init = errHeaders ? { status, headers: errHeaders } : { status };
        if (wantsJson) {
            const payload = objectCreate(null);
            defineOwn(payload, "error", msg, true);
            defineOwn(payload, "status", status, true);
            if (code !== undefined) {
                defineOwn(payload, "code", code, true);
            }
            if (details !== undefined) {
                defineOwn(payload, "details", details, true);
            }
            return json(payload, init);
        }
        return text(msg, init);
    }

    function internalServerErrorResponse(req) {
        return errorToResponse(new HttpError(500, "Internal Server Error", "VAEL_HTTP_INTERNAL"), req);
    }

    // ASCII OWS trim (SP / HTAB only, RFC 9110 §5.5): the Unicode-aware
    // `String.prototype.trim` would also strip NBSP and friends around
    // a Content-Length value, accepting representations the wire
    // grammar rejects.
    function trimAsciiOws(text) {
        let start = 0;
        let end = text.length;
        while (start < end) {
            const c = text[start];
            if (c !== " " && c !== "\t") break;
            start += 1;
        }
        while (end > start) {
            const c = text[end - 1];
            if (c !== " " && c !== "\t") break;
            end -= 1;
        }
        return stringSlice(text, start, end);
    }

    function parseDecimalDigits(text) {
        if (typeof text !== "string" || text.length === 0) {
            return null;
        }
        for (let i = 0; i < text.length; i += 1) {
            const code = stringCharCodeAt(text, i);
            if (code < 48 || code > 57) {
                return null;
            }
        }
        const n = makeNumber(text);
        return isSafeInteger(n) ? n : null;
    }


    // Best-effort cancel of a streaming Web `Response` body that is
    // about to be rejected without being read, so an already-started
    // `ReadableStream` source does not keep running (and buffering)
    // uncancellable after the throw. Sync throws and async cancel
    // rejections are swallowed; the cancel is fire-and-forget and
    // never awaited on the rejection path.
    function cancelWebResponseBodyBestEffort(res, inspectedStream) {
        try {
            const stream = inspectedStream !== null && inspectedStream !== undefined
                ? inspectedStream
                : responseBodyOf(res);
            if (stream === null || stream === undefined) return;
            // Genuine `ReadableStream` bodies are cancelled ONLY
            // through the bootstrap-captured pristine
            // `ReadableStream.prototype.cancel` — never mutable
            // `stream.cancel`, which guest code may shadow on the
            // instance (`stream.cancel = () => {}`) to keep an
            // unwanted stream running. The pristine call brand-
            // throws for foreign (non-`ReadableStream`) bodies;
            // only then fall back to the body's own `cancel`.
            let cancelPromise = null;
            let usedPristine = false;
            if (httpReadableStreamCancelFn) {
                try {
                    cancelPromise = httpReadableStreamCancelFn(stream);
                    usedPristine = true;
                } catch {
                    usedPristine = false;
                }
            }
            if (!usedPristine) {
                const cancel = stream.cancel;
                if (typeof cancel !== "function") return;
                cancelPromise = cancel.call(stream);
            }
            if (cancelPromise !== null && typeof cancelPromise === "object") {
                try {
                    promiseThen(cancelPromise, () => {}, () => {});
                } catch {
                    // Best-effort: cancel already invoked.
                }
            }
        } catch {
            // Swallow every sync cancel failure.
        }
    }

    async function readWebResponseBytes(res, limit, shutdownRegistry, meta) {
        // RFC 9110 §8.6: a HEAD response (and a 304) may carry the
        // representation's Content-Length with NO message body, so a
        // valid nonzero declaration on a null-body response is not a
        // mismatch for those — every other null-body case still
        // requires Content-Length 0/absent.
        const allowDeclaredNullBody = meta !== null && meta !== undefined
            && (meta.method === "HEAD" || meta.status === 304);
        let declared = null;
        const resHeaders = responseHeadersOf(res);
        if (resHeaders && (httpHeadersGetFn || typeof resHeaders.get === "function")) {
            const rawLen = headersGetOf(resHeaders, "content-length");
            if (typeof rawLen === "string") {
                const trimmedLen = trimAsciiOws(rawLen);
                declared = parseDecimalDigits(trimmedLen);
                if (declared === null) {
                    // Digit-only but > Number.MAX_SAFE_INTEGER: cancel a
                    // streaming body BEFORE rejecting (same path as an
                    // oversized declared length), so an already-started
                    // stream does not keep running unread.
                    let digitOnly = trimmedLen.length > 0;
                    for (let di = 0; di < trimmedLen.length && digitOnly; di += 1) {
                        const code = stringCharCodeAt(trimmedLen, di);
                        if (code < 48 || code > 57) digitOnly = false;
                    }
                    if (digitOnly) {
                        if (httpInspectWebResponseBody) {
                            let inspectedForCancel = null;
                            try {
                                inspectedForCancel = httpInspectWebResponseBody(res);
                            } catch {
                                inspectedForCancel = null;
                            }
                            if (inspectedForCancel && inspectedForCancel.kind === "stream") {
                                cancelWebResponseBodyBestEffort(res, inspectedForCancel.stream);
                            }
                        } else {
                            cancelWebResponseBodyBestEffort(res, null);
                        }
                    }
                    throw makeRangeError("invalid Web Response Content-Length");
                }
            }
        }
        // Buffered-body fast path via the private bootstrap inspection:
        // the byte length is known BEFORE any copy, so an oversized
        // buffered body is rejected before `Response.body` materializes
        // (and clones) its internal Uint8Array, and a legal body is
        // limit- and budget-checked BEFORE its bytes are read at all.
        // Inspection runs BEFORE the declared-length limit check so
        // the HEAD/304 exemption can be restricted STRICTLY to the
        // null-body path: a streaming/buffered body whose declared
        // length exceeds the per-response limit is rejected, never
        // exempted, and never pre-allocated at the declared size.
        let inspected = null;
        if (httpInspectWebResponseBody) {
            try {
                inspected = httpInspectWebResponseBody(res);
            } catch {
                inspected = null;
            }
        }
        if (inspected && inspected.kind === "unusable") {
            throw makeTypeError("Web Response body has already been used");
        }
        if (inspected && inspected.kind === "null") {
            if (declared !== null && declared !== 0 && !allowDeclaredNullBody) {
                throw makeRangeError("Web Response Content-Length does not match body size");
            }
            return { bytes: new makeUint8Array(0), chargedBytes: 0 };
        }
        if (inspected && declared !== null && declared > limit) {
            // Streaming bodies only: cancel the already-started
            // stream BEFORE rejecting so its source stops, instead
            // of leaving it running with nobody reading.
            if (inspected.kind === "stream") {
                cancelWebResponseBodyBestEffort(res, inspected.stream);
            }
            throw makeRangeError("Web Response body exceeds maximum size");
        }
        if (inspected && inspected.kind === "buffered") {
            const byteLength = inspected.byteLength;
            if (
                typeof byteLength !== "number" ||
                !isInteger(byteLength) ||
                byteLength < 0
            ) {
                throw new makeTypeError(
                    "Web Response body cannot be read with a bounded streaming reader",
                );
            }
            if (byteLength > limit) {
                throw makeRangeError("Web Response body exceeds maximum size");
            }
            if (declared !== null && declared !== byteLength) {
                throw makeRangeError("Web Response Content-Length does not match body size");
            }
            // Graceful close does NOT reject an already-buffered body:
            // this fast path is a synchronous, fully-bounded copy (the
            // byte length was limit- and budget-checked above), so an
            // in-flight handler that resolves to a buffered `Response`
            // after `close()` was called still finishes within the
            // drain window instead of failing with a spurious 500. The
            // native drain/deadline abort remains the hard stop; only
            // genuinely streaming reads are cancelled on shutdown.
            if (webResponseBufferedBytes + byteLength > WEB_RESPONSE_BUFFER_BUDGET_BYTES) {
                throw makeRangeError("Web Response body exceeds maximum size");
            }
            // Reserve BEFORE reading/copying any bytes; `read()` itself
            // performs no clone (it transfers the internal store). The
            // charge TRANSFERS to the caller on success (released at
            // native handoff / `mux.fetch()` return / error paths);
            // only a failed copy releases it here.
            webResponseBufferedBytes += byteLength;
            try {
                const source = inspected.read();
                assertGenuineUint8Array(
                    source,
                    "Web Response body chunk must be a Uint8Array",
                );
                if (typedArrayByteLength(source) !== byteLength) {
                    throw new makeTypeError(
                        "Web Response body cannot be read with a bounded streaming reader",
                    );
                }
                const buffered = new makeUint8Array(byteLength);
                if (byteLength > 0) {
                    typedArraySet(buffered, source, 0);
                }
                return { bytes: buffered, chargedBytes: byteLength };
            } catch (err) {
                webResponseBufferedBytes -= byteLength;
                throw err;
            }
        }
        const body =
            inspected && inspected.kind === "stream" && inspected.stream !== null && inspected.stream !== undefined
                ? inspected.stream
                : responseBodyOf(res);
        if (body === null || body === undefined) {
            if (declared !== null && declared !== 0 && !allowDeclaredNullBody) {
                throw makeRangeError("Web Response Content-Length does not match body size");
            }
            return { bytes: new makeUint8Array(0), chargedBytes: 0 };
        }
        // Foreign (uninspectable) streaming bodies get the same
        // declared-length cap before any pre-allocation below; the
        // null-body exemption above is the ONLY bypass.
        if (declared !== null && declared > limit) {
            cancelWebResponseBodyBestEffort(res, body);
            throw makeRangeError("Web Response body exceeds maximum size");
        }
        // Bounded streaming read ONLY. There is deliberately no
        // `arrayBuffer()` fallback: it can allocate arbitrarily beyond
        // `limit` before any length check and stays pending/uncancelled
        // across shutdown. A body without a usable streaming reader is
        // rejected immediately.
        if (!(httpReadableStreamGetReaderFn || typeof body.getReader === "function")) {
            throw new makeTypeError(
                "Web Response body cannot be read with a bounded streaming reader",
            );
        }
        let reader;
        try {
            reader = streamGetReaderOf(body);
        } catch {
            throw new makeTypeError(
                "Web Response body cannot be read with a bounded streaming reader",
            );
        }
        if (reader === null || (typeof reader !== "object" && typeof reader !== "function")) {
            throw new makeTypeError(
                "Web Response body cannot be read with a bounded streaming reader",
            );
        }
        let out = new makeUint8Array(0);
        let capacity = 0;
        let total = 0;
        let chunkCount = 0;
        let readCount = 0;
        let emptyReads = 0;
        let reserved = 0;
        let released = false;
        // Absolute start of this bounded streaming read (monotonic
        // ms), anchoring the whole-body response timeout raced by
        // every `readStep` below. ONE timer is armed per stream (in
        // the first `readStep`): arming a timer per chunk would make
        // a tight chunk loop pay timer-wheel costs on every read.
        let streamReadStartedAt = null;
        let streamDeadlineTimer = null;
        let streamTimedOut = false;
        let activeRejectRead = null;
        function releaseReserved() {
            if (!released && reserved > 0) {
                webResponseBufferedBytes -= reserved;
                reserved = 0;
            }
            released = true;
        }
        async function cancelBounded() {
            let cancelPromise;
            try {
                cancelPromise = readerCancelOf(reader);
            } catch {
                return;
            }
            if (!cancelPromise || typeof cancelPromise !== "object") {
                return;
            }
            await new makePromise((resolve) => {
                let settled = false;
                const finish = () => {
                    if (settled) return;
                    settled = true;
                    resolve(undefined);
                };
                if (setTimer !== null) {
                    setTimer(finish, WEB_RESPONSE_CANCEL_TIMEOUT_MS);
                }
                try {
                    promiseThen(cancelPromise, finish, finish);
                } catch {
                    finish();
                }
            });
        }
        async function abortAndThrow(error) {
            out = new makeUint8Array(0);
            capacity = 0;
            total = 0;
            chunkCount = 0;
            releaseReserved();
            await cancelBounded();
            throw error;
        }
        function ensureCapacity(needed) {
            if (needed <= capacity) return true;
            let nextCapacity = capacity > 0 ? capacity * 2 : 8192;
            if (nextCapacity < needed) nextCapacity = needed;
            if (nextCapacity > limit && needed <= limit) nextCapacity = needed;
            if (nextCapacity < needed) nextCapacity = needed;
            // Reserve the FULL new capacity BEFORE allocating, so the
            // old and new buffers are both charged simultaneously
            // during allocation and copy (exact peak accounting).
            if (webResponseBufferedBytes + nextCapacity > WEB_RESPONSE_BUFFER_BUDGET_BYTES) {
                return false;
            }
            const oldCapacity = capacity;
            const oldOut = out;
            webResponseBufferedBytes += nextCapacity;
            reserved += nextCapacity;
            released = false;
            let grown;
            try {
                grown = new makeUint8Array(nextCapacity);
                if (oldCapacity > 0) {
                    typedArraySet(grown, oldOut);
                }
            } catch (err) {
                webResponseBufferedBytes -= nextCapacity;
                reserved -= nextCapacity;
                if (reserved === 0) released = true;
                throw err;
            }
            out = grown;
            capacity = nextCapacity;
            // Drop the old reference and release its capacity now
            // that the copy is complete.
            if (oldCapacity > 0) {
                webResponseBufferedBytes -= oldCapacity;
                reserved -= oldCapacity;
            }
            return true;
        }
        // Client disconnect for live server requests: ONE native
        // wait registered for this whole drain. When it fires it
        // rejects the currently-pending read (via `activeRejectRead`,
        // exactly like the stream deadline timer), and the loop's
        // catch cancels the reader — so a client that goes away
        // mid-stream frees the request slot and buffer reservation
        // immediately instead of pinning them until `writeTimeoutMs`.
        const disconnectRid =
            meta && typeof meta.requestRid === "number" && meta.requestRid >= 0
                ? meta.requestRid
                : -1;
        let disconnectFired = false;
        let disconnectWaiterId = 0;
        let disconnectWaitCancelled = false;
        if (disconnectRid >= 0 && typeof opWaitDisconnect === "function") {
            disconnectWaiterId = nextDisconnectWaiterId;
            nextDisconnectWaiterId += 1;
            if (nextDisconnectWaiterId > 2147483647) nextDisconnectWaiterId = 1;
            const thisWaiterId = disconnectWaiterId;
            try {
                promiseThen(
                    opWaitDisconnect(disconnectRid, thisWaiterId),
                    (disconnected) => {
                        if (disconnected && !disconnectWaitCancelled) {
                            disconnectFired = true;
                            if (activeRejectRead !== null) {
                                activeRejectRead(
                                    brandedClientDisconnect(
                                        "client disconnected while reading Web Response body",
                                    ),
                                );
                            }
                        }
                    },
                    () => {
                        // Best-effort: poll fallback in `readStep`.
                    },
                );
            } catch {
                // Best-effort: poll fallback in `readStep`.
                disconnectWaiterId = 0;
            }
        }
        // Remove this drain's native waiter when the drain finishes
        // (normally or not; see the `finally` below) so completed
        // drains never accumulate waiters on the request across
        // multiple drains in one dispatch.
        function cancelDisconnectWait() {
            if (disconnectWaiterId === 0) return;
            disconnectWaitCancelled = true;
            const waiterId = disconnectWaiterId;
            disconnectWaiterId = 0;
            if (disconnectRid >= 0 && typeof opCancelDisconnectWait === "function") {
                try {
                    opCancelDisconnectWait(disconnectRid, waiterId);
                } catch {
                    // Best-effort: request teardown drops the waiter.
                }
            }
        }
        function clientDisconnected() {
            if (disconnectFired) return true;
            if (disconnectRid >= 0 && typeof opIsDisconnected === "function") {
                try {
                    return opIsDisconnected(disconnectRid) === true;
                } catch {
                    return false;
                }
            }
            return false;
        }

        async function readStep() {
            if (clientDisconnected()) {
                throw brandedClientDisconnect(
                    "client disconnected while reading Web Response body",
                );
            }
            // Shutdown check BEFORE registering (and again immediately
            // after registration, below): `reader.read()` setup can run
            // reentrant user `pull` code that calls `server.close()`
            // synchronously, so the cancel hook must already be in the
            // registry BEFORE the read is invoked — otherwise the
            // shutdown snapshot misses it and the read hangs.
            if (shutdownRegistry && shutdownRegistry.triggered) {
                throw makeRangeError(
                    "server is shutting down while reading Web Response body",
                );
            }
            // Effective absolute deadline for this read: the drain
            // deadline once shutdown begins, and/or the whole-body
            // response timeout (`responseTimeoutMs`, from the
            // server's `writeTimeoutMs`) anchored at the first read.
            // A stream that never enqueues therefore aborts within
            // the configured timeout instead of hanging forever, and
            // the loop's catch cancels the reader and releases the
            // request slot promptly.
            if (streamTimedOut) {
                throw makeRangeError("Web Response body read timed out");
            }
            let readDeadlineAt = null;
            if (shutdownRegistry) {
                if (typeof shutdownRegistry.deadlineAt === "number") {
                    readDeadlineAt = shutdownRegistry.deadlineAt;
                }
                const timeoutMs = shutdownRegistry.responseTimeoutMs;
                if (typeof timeoutMs === "number" && timeoutMs >= 1 && timeoutMs <= 600000) {
                    if (streamReadStartedAt === null) {
                        streamReadStartedAt = monotonicNow();
                    }
                    const bodyDeadlineAt = streamReadStartedAt + timeoutMs;
                    // ALWAYS the sooner of the body-read deadline and
                    // the outer (shutdown / `ServeMux.fetch`) deadline:
                    // time already spent in the handler before the
                    // first read is never added back on top of the
                    // outer timeout.
                    const outerDeadlineAt = typeof shutdownRegistry.deadlineAt === "number"
                        ? shutdownRegistry.deadlineAt
                        : null;
                    const deadlineAt = outerDeadlineAt === null
                        ? bodyDeadlineAt
                        : Math.min(bodyDeadlineAt, outerDeadlineAt);
                    readDeadlineAt = readDeadlineAt === null
                        ? deadlineAt
                        : Math.min(readDeadlineAt, deadlineAt);
                    // Arm the single whole-stream deadline timer on
                    // the first read: on expiry it cancels the reader
                    // and rejects the currently-pending read.
                    if (streamDeadlineTimer === null && setTimer !== null) {
                        streamDeadlineTimer = setTimer(() => {
                            streamDeadlineTimer = null;
                            streamTimedOut = true;
                            try {
                                const cancelPromise = readerCancelOf(reader);
                                if (cancelPromise && typeof cancelPromise === "object") {
                                    promiseThen(cancelPromise, () => {}, () => {});
                                }
                            } catch { /* bounded cancel runs in the loop catch */ }
                            if (activeRejectRead !== null) {
                                activeRejectRead(
                                    makeRangeError("Web Response body read timed out"),
                                );
                            }
                        }, Math.max(0, mathCeil(deadlineAt - monotonicNow())));
                    }
                }
            }
            const hasHooks = !!shutdownRegistry && !!shutdownRegistry.hooks;
            if (!hasHooks && readDeadlineAt === null && disconnectRid < 0) {
                return readerReadOf(reader);
            }
            if (readDeadlineAt !== null && monotonicNow() >= readDeadlineAt) {
                throw makeRangeError("Web Response body read timed out");
            }
            // Per-read race promise (discarded when this read settles):
            // register ONE cancel hook for exactly this read and remove
            // it in `finally` immediately on completion, so completed
            // reads leave zero references on the server registry. The
            // same race rejects on timeout/disconnect, cancelling the
            // reader via `reader.cancel()`.
            let resolveRead = null;
            let rejectRead = null;
            const raced = new makePromise((resolve, reject) => {
                resolveRead = resolve;
                rejectRead = reject;
            });
            const cancelHook = () => {
                if (rejectRead !== null) {
                    rejectRead(
                        makeRangeError(
                            "server is shutting down while reading Web Response body",
                        ),
                    );
                }
            };
            activeRejectRead = rejectRead;
            if (hasHooks) {
                setAdd(shutdownRegistry.hooks, cancelHook);
            }
            // Re-check immediately after registration: if shutdown fired
            // during registration setup, abort synchronously instead of
            // starting a read nobody will cancel.
            if (shutdownRegistry && shutdownRegistry.triggered) {
                if (activeRejectRead === rejectRead) activeRejectRead = null;
                if (hasHooks) setDelete(shutdownRegistry.hooks, cancelHook);
                throw makeRangeError(
                    "server is shutting down while reading Web Response body",
                );
            }
            let readPromise;
            try {
                readPromise = readerReadOf(reader);
            } catch (err) {
                if (activeRejectRead === rejectRead) activeRejectRead = null;
                if (hasHooks) setDelete(shutdownRegistry.hooks, cancelHook);
                throw err;
            }
            try {
                promiseThen(
                    readPromise,
                    (value) => {
                        if (resolveRead !== null) resolveRead(value);
                    },
                    (err) => {
                        if (rejectRead !== null) rejectRead(err);
                    },
                );
            } catch (err) {
                if (activeRejectRead === rejectRead) activeRejectRead = null;
                if (hasHooks) setDelete(shutdownRegistry.hooks, cancelHook);
                throw err;
            }
            try {
                return await raced;
            } finally {
                if (activeRejectRead === rejectRead) activeRejectRead = null;
                if (hasHooks) setDelete(shutdownRegistry.hooks, cancelHook);
            }
        }
        // Single try/finally around the ENTIRE read + trim sequence:
        // any throw (including a failing trim allocation) releases
        // 100% of `reserved` (old capacity AND any trim reservation).
        // On SUCCESS the remaining `reserved` charge (== exact body
        // length) transfers to the caller instead of being released.
        let chargeTransferred = false;
        try {
            try {
                if (declared !== null && declared > limit) {
                    await abortAndThrow(
                        makeRangeError("Web Response body exceeds maximum size"),
                    );
                }
                if (declared !== null && declared > 0) {
                    if (!ensureCapacity(declared)) {
                        await abortAndThrow(makeRangeError("Web Response body exceeds maximum size"));
                    }
                }
                for (;;) {
                    readCount += 1;
                    if (readCount > MAX_WEB_RESPONSE_READS) {
                        await abortAndThrow(
                            makeRangeError("Web Response body exceeds maximum read count"),
                        );
                    }
                    const step = await readStep();
                    if (!step || step.done) {
                        break;
                    }
                    const chunk = step.value;
                    assertGenuineUint8Array(
                        chunk,
                        "Web Response body chunk must be a Uint8Array",
                    );
                    const chunkLen = typedArrayByteLength(chunk);
                    if (chunkLen === 0) {
                        emptyReads += 1;
                        if (emptyReads > MAX_EMPTY_READS) {
                            await abortAndThrow(
                                makeRangeError("Web Response body exceeds maximum read count"),
                            );
                        }
                        continue;
                    }
                    chunkCount += 1;
                    if (chunkCount > MAX_WEB_RESPONSE_CHUNKS) {
                        await abortAndThrow(
                            makeRangeError("Web Response body exceeds maximum chunk count"),
                        );
                    }
                    const nextTotal = total + chunkLen;
                    if (nextTotal > limit) {
                        await abortAndThrow(
                            makeRangeError("Web Response body exceeds maximum size"),
                        );
                    }
                    // Reserve/grow FIRST (full new-capacity peak charged
                    // before copying), then copy directly from `chunk`
                    // into `out` — NEVER a `chunk.slice()` subview copy,
                    // which would allocate an unbudgeted temporary.
                    if (!ensureCapacity(nextTotal)) {
                        await abortAndThrow(
                            makeRangeError("Web Response body exceeds maximum size"),
                        );
                    }
                    typedArraySet(out, chunk, total);
                    total = nextTotal;
                }
            } catch (err) {
                if (!released) {
                    out = new makeUint8Array(0);
                    capacity = 0;
                    total = 0;
                    releaseReserved();
                    await cancelBounded();
                }
                throw err;
            }
            if (declared !== null && declared !== total) {
                await abortAndThrow(
                    makeRangeError("Web Response Content-Length does not match body size"),
                );
            }
            let result;
            if (total === 0) {
                result = new makeUint8Array(0);
            } else if (capacity > total) {
                // Never return an oversized backing buffer: reserve the
                // exact `total` BEFORE slicing (peak = old capacity +
                // trimmed copy), then release the old capacity right
                // after copying into the exact-size buffer. If slicing
                // throws, the outer `finally` releases BOTH charges.
                if (webResponseBufferedBytes + total > WEB_RESPONSE_BUFFER_BUDGET_BYTES) {
                    await abortAndThrow(
                        makeRangeError("Web Response body exceeds maximum size"),
                    );
                }
                webResponseBufferedBytes += total;
                reserved += total;
                released = false;
                const oldCapacity = capacity;
                // Species-free trim: `TypedArray.prototype.slice` consults
                // `Symbol.species`, which hostile code can poison; build
                // the exact-size copy directly with captured primordials.
                const trimmed = new makeUint8Array(total);
                typedArraySet(
                    trimmed,
                    new makeUint8Array(typedArrayBufferOf(out), typedArrayByteOffsetOf(out), total),
                    0,
                );
                webResponseBufferedBytes -= oldCapacity;
                reserved -= oldCapacity;
                out = new makeUint8Array(0);
                capacity = 0;
                result = trimmed;
            } else {
                result = out;
            }
            // Transfer (do not release) the exact-body charge: the
            // caller records it against the returned bytes and
            // releases it at native handoff / error / finally.
            const chargedBytes = reserved;
            chargeTransferred = true;
            return { bytes: result, chargedBytes };
        } finally {
            cancelDisconnectWait();
            if (streamDeadlineTimer !== null) {
                const timer = streamDeadlineTimer;
                streamDeadlineTimer = null;
                if (clearTimer !== null) {
                    try { clearTimer(timer); } catch { /* best-effort */ }
                }
            }
            if (!chargeTransferred && !released && reserved > 0) {
                webResponseBufferedBytes -= reserved;
                reserved = 0;
                released = true;
            }
            try {
                readerReleaseLockOf(reader);
            } catch {
                // Best-effort lock release.
            }
        }
    }

    async function normalizeHandlerResponse(result, ctx, limitOverride) {
        if (result && weakMapHas(responseState, result)) {
            return result;
        }
        if (isWebResponseBrand(result)) {
            const status = responseStatusOf(result);
            if (status === 0) {
                throw makeRangeError(
                    "Web Response status 0 (opaque or network error) cannot be used as a handler response",
                );
            }
            if (!isInteger(status) || status < 200 || status > 599) {
                throw makeRangeError(
                    "Web Response status must be an integer between 200 and 599",
                );
            }
            let limit = DEFAULT_MAX_BODY_BYTES;
            if (typeof limitOverride === "number" && limitOverride > 0) {
                limit = limitOverride;
            } else if (ctx) {
                const ctxLimit = weakMapGet(contextLimits, ctx);
                if (typeof ctxLimit === "number" && ctxLimit > 0) {
                    limit = ctxLimit;
                }
            }
            if (limit > DEFAULT_RESPONSE_BUDGET_BYTES) {
                limit = DEFAULT_RESPONSE_BUDGET_BYTES;
            }
            const shutdownHook = ctx ? weakMapGet(contextShutdowns, ctx) : undefined;
            const requestMethod = ctx ? weakMapGet(contextRequestMethods, ctx) : undefined;
            const requestRid = ctx ? weakMapGet(contextRequestRids, ctx) : undefined;
            // Snapshot & freeze the validated headers (including the
            // validated Content-Length) BEFORE awaiting the async
            // body drain: stream `pull` code runs during the drain
            // and may mutate this still-live Web `Response`'s
            // headers. Everything downstream of the drain — native
            // handoff and `ServeMux.fetch()` return alike — uses
            // THIS immutable snapshot, never a post-await re-read.
            const headers = [];
            const resultHeaders = responseHeadersOf(result);
            if (resultHeaders && (httpHeadersForEachFn || typeof resultHeaders.forEach === "function")) {
                headersForEachOf(resultHeaders, (value, name) => {
                    const headerName = makeString(name);
                    const headerValue = makeString(value);
                    validateHeader(headerName, headerValue);
                    appendOwn(headers, freeze([stringToLowerCase(headerName), headerValue]));
                });
            }
            freeze(headers);
            const drained = await readWebResponseBytes(result, limit, shutdownHook || null, {
                method: typeof requestMethod === "string" ? requestMethod : null,
                status: status,
                requestRid: typeof requestRid === "number" ? requestRid : -1,
            });
            const bytes = drained.bytes;
            // Record the transferred drain charge against these exact
            // bytes NOW (before returning to middleware/native
            // admission): the `HttpResponse` constructed below adopts
            // it, and every throw path from here releases it.
            if (drained.chargedBytes > 0) {
                // Strictly `{ bytes, released }`: NO reference to
                // `bytes` (the finalizer target) or any response, so
                // the backstop registration can never keep the target
                // alive through its held value.
                weakMapSet(chargedBodyBytes, bytes, {
                    bytes: drained.chargedBytes,
                    released: false,
                });
            }
            try {
                if (
                    (status === 204 || status === 205 || status === 304) &&
                    typedArrayByteLength(bytes) > 0
                ) {
                    throw makeRangeError("204, 205, and 304 responses must not include a body");
                }
                return new HttpResponse(HTTP_RESPONSE_TOKEN, status, headers, bytes);
            } catch (err) {
                releaseChargedBodyBytes(bytes);
                throw err;
            }
        }
        throw makeTypeError("handler must return an HttpResponse or Response");
    }

    function composeWithList(middlewares) {
        for (let i = 0; i < middlewares.length; i++) {
            if (typeof middlewares[i] !== "function") {
                throw makeTypeError("every middleware passed to compose must be a function");
            }
        }
        return function composedMiddleware(next) {
            if (typeof next !== "function") {
                throw makeTypeError("next handler must be a function");
            }
            let current = next;
            for (let i = middlewares.length - 1; i >= 0; i--) {
                const mw = middlewares[i];
                const wrapped = mw(current);
                if (typeof wrapped !== "function") {
                    throw makeTypeError("middleware must return a handler function");
                }
                current = async function middlewareHandler(req, ctx) {
                    const result = await wrapped(req, ctx);
                    return await normalizeHandlerResponse(result, ctx);
                };
            }
            return current;
        };
    }

    function compose() {
        return composeWithList(arguments);
    }

    function recover(options) {
        if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
            throw new makeTypeError("recover options must be an object");
        }
        const onError = options ? ownField(options, "onError") : undefined;
        if (onError !== undefined && typeof onError !== "function") {
            throw new makeTypeError("recover options.onError must be a function");
        }
        return function recoverMiddleware(next) {
            return async function recoverHandler(req, ctx) {
                try {
                    return await next(req, ctx);
                } catch (err) {
                    // Branded client-disconnect errors rethrow untouched
                    // (no `onError` observer, no 500): the server's
                    // disconnect guard catches them and frees the slot
                    // immediately.
                    if (isBrandedClientDisconnect(err)) {
                        throw err;
                    }
                    if (err instanceof HttpError) {
                        return errorToResponse(err, req);
                    }
                    if (onError) {
                        try {
                            onError(err, req, ctx);
                        } catch {
                            // Never let an error observer break recovery.
                        }
                    }
                    return internalServerErrorResponse(req);
                }
            };
        };
    }

    function isSafeRequestId(value) {
        if (typeof value !== "string" || value.length === 0 || value.length > 128) {
            return false;
        }
        for (let i = 0; i < value.length; i++) {
            const code = stringCharCodeAt(value, i);
            const ok =
                (code >= 48 && code <= 57) ||
                (code >= 65 && code <= 90) ||
                (code >= 97 && code <= 122) ||
                code === 45 ||
                code === 46 ||
                code === 95;
            if (!ok) {
                return false;
            }
        }
        return true;
    }

    function requestId(options) {
        if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
            throw new makeTypeError("requestId options must be an object");
        }
        const headerNameOpt = options ? ownField(options, "headerName") : undefined;
        const headerName = headerNameOpt !== undefined ? headerNameOpt : "x-request-id";
        if (typeof headerName !== "string") {
            throw new makeTypeError("requestId options.headerName must be a string");
        }
        // Validate the name as supplied BEFORE lowercasing: lowercasing can
        // turn some non-token code points (e.g. U+212A KELVIN SIGN) into an
        // ASCII token character and mask an invalid header name.
        validateHeader(headerName, "id");
        const lowerHeader = stringToLowerCase(headerName);

        const generator = options ? ownField(options, "generator") : undefined;
        if (generator !== undefined && typeof generator !== "function") {
            throw new makeTypeError("requestId options.generator must be a function");
        }

        return function requestIdMiddleware(next) {
            return async function requestIdHandler(req, ctx) {
                const incoming = req.header(lowerHeader);
                let id = incoming !== undefined && isSafeRequestId(incoming) ? incoming : undefined;
                if (id === undefined) {
                    id = generator ? makeString(generator()) : unwrap(opRandomId()).id;
                    validateHeader(lowerHeader, id);
                }
                if (ctx && ctx.state && typeof ctx.state === "object") {
                    defineOwn(ctx.state, "requestId", id, true);
                }
                const res = await next(req, ctx);
                const resState = getResponseInternal(res);
                const nextHeaders = replaceOrAppendHeader(resState.headersList, lowerHeader, id);
                return new HttpResponse(HTTP_RESPONSE_TOKEN, res.status, nextHeaders, resState.bodyBytes);
            };
        };
    }

    function sanitizeLogText(value) {
        const text = makeString(value);
        let out = "";
        let lastClean = 0;
        for (let i = 0; i < text.length; i++) {
            const code = stringCharCodeAt(text, i);
            if (
                code <= 0x1f ||
                code === 0x7f ||
                (code >= 0x80 && code <= 0x9f) ||
                code === 0x2028 ||
                code === 0x2029
            ) {
                if (i > lastClean) {
                    out += stringSlice(text, lastClean, i);
                }
                if (code === 0x2028) {
                    out += "\\u2028";
                } else if (code === 0x2029) {
                    out += "\\u2029";
                } else {
                    const hex = numberToString(code, 16);
                    out += code < 0x10 ? `\\x0${hex}` : `\\x${hex}`;
                }
                lastClean = i + 1;
            }
        }
        if (lastClean === 0) {
            return text;
        }
        if (lastClean < text.length) {
            out += stringSlice(text, lastClean);
        }
        return out;
    }

    function logger(options) {
        if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
            throw new makeTypeError("logger options must be an object");
        }
        const sink = options ? ownField(options, "sink") : undefined;
        if (sink !== undefined && typeof sink !== "function") {
            throw new makeTypeError("logger options.sink must be a function");
        }
        return function loggerMiddleware(next) {
            return async function loggerHandler(req, ctx) {
                const startedAt = dateNow();
                let status = 500;
                try {
                    const res = await next(req, ctx);
                    if (weakMapHas(responseState, res)) {
                        status = res.status;
                    }
                    return res;
                } catch (err) {
                    if (err instanceof HttpError) {
                        status = err.status;
                    }
                    throw err;
                } finally {
                    const durationMs = mathMax(0, dateNow() - startedAt);
                    const entry = freeze({
                        method: req.method,
                        path: req.path,
                        status,
                        durationMs,
                        requestId:
                            ctx && ctx.state && typeof ctx.state.requestId === "string"
                                ? ctx.state.requestId
                                : undefined,
                    });
                    const ridPart = entry.requestId ? ` requestId=${sanitizeLogText(entry.requestId)}` : "";
                    const line = `${sanitizeLogText(entry.method)} ${sanitizeLogText(entry.path)} ${entry.status} ${entry.durationMs}ms${ridPart}`;
                    if (sink) {
                        sink(entry, line);
                    } else {
                        consoleInfo(line);
                    }
                }
            };
        };
    }

    function securityHeaders(options) {
        if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
            throw new makeTypeError("securityHeaders options must be an object");
        }
        const cto = options ? ownField(options, "contentTypeOptions") : undefined;
        const fo = options ? ownField(options, "frameOptions") : undefined;
        const rp = options ? ownField(options, "referrerPolicy") : undefined;
        const defaults = [
            ["x-content-type-options", cto !== undefined ? cto : "nosniff"],
            ["x-frame-options", fo !== undefined ? fo : "DENY"],
            ["referrer-policy", rp !== undefined ? rp : "no-referrer"],
        ];
        const enabled = [];
        for (let i = 0; i < defaults.length; i++) {
            const name = defaults[i][0];
            const val = defaults[i][1];
            if (val === false) {
                continue;
            }
            if (typeof val !== "string") {
                throw new makeTypeError(`securityHeaders ${name} value must be a string or false`);
            }
            validateHeader(name, val);
            appendOwn(enabled, [name, val]);
        }

        return function securityHeadersMiddleware(next) {
            return async function securityHeadersHandler(req, ctx) {
                const res = await next(req, ctx);
                const resState = getResponseInternal(res);
                let nextHeaders = resState.headersList;
                for (let i = 0; i < enabled.length; i++) {
                    nextHeaders = setHeaderIfAbsent(nextHeaders, enabled[i][0], enabled[i][1]);
                }
                return new HttpResponse(HTTP_RESPONSE_TOKEN, res.status, nextHeaders, resState.bodyBytes);
            };
        };
    }

    function isHttpToken(text) {
        if (typeof text !== "string" || text.length === 0) {
            return false;
        }
        for (let i = 0; i < text.length; i += 1) {
            const code = stringCharCodeAt(text, i);
            const isTchar =
                (code >= 48 && code <= 57) ||
                (code >= 65 && code <= 90) ||
                (code >= 97 && code <= 122) ||
                code === 33 || // !
                code === 35 || // #
                code === 36 || // $
                code === 37 || // %
                code === 38 || // &
                code === 39 || // '
                code === 42 || // *
                code === 43 || // +
                code === 45 || // -
                code === 46 || // .
                code === 94 || // ^
                code === 95 || // _
                code === 96 || // `
                code === 124 || // |
                code === 126; // ~
            if (!isTchar) {
                return false;
            }
        }
        return true;
    }

    function cors(options) {
        if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
            throw new makeTypeError("cors options must be an object");
        }
        const originRaw = options ? ownField(options, "origin") : undefined;
        const methodsRaw = options ? ownField(options, "methods") : undefined;
        const allowHeadersRaw = options ? ownField(options, "allowHeaders") : undefined;
        const exposeHeadersRaw = options ? ownField(options, "exposeHeaders") : undefined;
        const credentialsRaw = options ? ownField(options, "credentials") : undefined;
        const maxAgeRaw = options ? ownField(options, "maxAge") : undefined;

        const originOpt = originRaw !== undefined ? originRaw : false;
        const methodsOpt =
            methodsRaw !== undefined
                ? methodsRaw
                : ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
        const allowHeadersOpt =
            allowHeadersRaw !== undefined ? allowHeadersRaw : ["Content-Type", "Authorization"];
        const exposeHeadersOpt = exposeHeadersRaw !== undefined ? exposeHeadersRaw : [];
        if (credentialsRaw !== undefined && typeof credentialsRaw !== "boolean") {
            throw new makeTypeError("cors options.credentials must be a boolean");
        }
        const credentials = credentialsRaw === true;
        const maxAge = maxAgeRaw !== undefined ? maxAgeRaw : 86400;

        if (credentials && (originOpt === "*" || originOpt === false || originRaw === undefined)) {
            throw new makeTypeError("cors cannot combine origin '*' with credentials: true");
        }
        if (
            originOpt !== false &&
            typeof originOpt !== "string" &&
            !arrayIsArray(originOpt) &&
            typeof originOpt !== "function"
        ) {
            throw new makeTypeError("cors options.origin must be a string, string[], or function");
        }
        if (arrayIsArray(originOpt)) {
            for (let i = 0; i < originOpt.length; i++) {
                if (typeof originOpt[i] !== "string") {
                    throw new makeTypeError("cors options.origin array entries must be strings");
                }
            }
        }
        if (!arrayIsArray(methodsOpt)) {
            throw new makeTypeError("cors options.methods must be an array of strings");
        }
        if (!arrayIsArray(allowHeadersOpt)) {
            throw new makeTypeError("cors options.allowHeaders must be an array of strings");
        }
        if (!arrayIsArray(exposeHeadersOpt)) {
            throw new makeTypeError("cors options.exposeHeaders must be an array of strings");
        }
        if (!isInteger(maxAge) || maxAge < 0) {
            throw new makeRangeError("cors options.maxAge must be a non-negative integer");
        }

        const allowMethodsStr = arrayJoin(methodsOpt, ", ");
        const allowHeadersStr = arrayJoin(allowHeadersOpt, ", ");
        const exposeHeadersStr = arrayJoin(exposeHeadersOpt, ", ");
        if (allowMethodsStr) validateHeader("access-control-allow-methods", allowMethodsStr);
        if (allowHeadersStr) validateHeader("access-control-allow-headers", allowHeadersStr);
        if (exposeHeadersStr) validateHeader("access-control-expose-headers", exposeHeadersStr);

        const dynamicOrigin = originOpt !== "*";

        function resolveAllowedOrigin(reqOrigin, req) {
            if (originOpt === false) return null;
            if (typeof originOpt === "string") {
                if (originOpt === "*") {
                    return "*";
                }
                return reqOrigin === originOpt ? originOpt : null;
            }
            if (arrayIsArray(originOpt)) {
                if (!reqOrigin) return null;
                for (let i = 0; i < originOpt.length; i++) {
                    if (originOpt[i] === reqOrigin) {
                        return reqOrigin;
                    }
                }
                return null;
            }
            if (!reqOrigin) return null;
            const decision = originOpt(reqOrigin, req);
            if (decision === true) return reqOrigin;
            if (typeof decision === "string" && decision.length > 0) {
                if (credentials && decision === "*") return null;
                return decision;
            }
            return null;
        }

        return function corsMiddleware(next) {
            return async function corsHandler(req, ctx) {
                const reqOrigin = req.header("origin");
                const allowedOrigin = resolveAllowedOrigin(reqOrigin, req);

                if (
                    req.method === "OPTIONS" &&
                    originOpt !== false &&
                    typeof reqOrigin === "string" &&
                    reqOrigin.length > 0 &&
                    // Present-but-empty `Access-Control-Request-Method` is
                    // an invalid preflight (rejected below), never a
                    // fall-through to ordinary CORS handling.
                    typeof req.header("access-control-request-method") === "string"
                ) {
                    // Validate the requested method (case-sensitive) and every
                    // requested header (case-insensitive, unless "*"
                    // configured) against the configured allowlists BEFORE
                    // emitting any Access-Control-Allow-* header or the 204.
                    const requestedMethod = stringTrim(
                        req.header("access-control-request-method"),
                    );
                    // Always validate token syntax, even under a "*"
                    // wildcard. With credentials, "*" is NOT a wildcard
                    // shortcut for methods or headers (Fetch CORS): only an
                    // explicit configured entry matches.
                    let methodAllowed = isHttpToken(requestedMethod);
                    if (methodAllowed) {
                        methodAllowed = false;
                        for (let i = 0; i < methodsOpt.length; i += 1) {
                            if (methodsOpt[i] === requestedMethod) {
                                methodAllowed = true;
                                break;
                            }
                            if (!credentials && methodsOpt[i] === "*") {
                                methodAllowed = true;
                                break;
                            }
                        }
                    }
                    let headersAllowed = true;
                    const requestedHeadersRaw = req.header("access-control-request-headers");
                    // Present-but-empty (or all-empty-tokens)
                    // `Access-Control-Request-Headers` is an invalid
                    // preflight: zero valid tokens rejects below.
                    if (typeof requestedHeadersRaw === "string") {
                        const wildcardHeaders =
                            !credentials &&
                            (() => {
                                for (let i = 0; i < allowHeadersOpt.length; i += 1) {
                                    if (allowHeadersOpt[i] === "*") {
                                        return true;
                                    }
                                }
                                return false;
                            })();
                        const tokens = stringSplit(requestedHeadersRaw, ",");
                        let validTokenCount = 0;
                        for (let t = 0; t < tokens.length && headersAllowed; t += 1) {
                            const rawToken = stringTrim(tokens[t]);
                            if (rawToken.length === 0) {
                                continue;
                            }
                            validTokenCount += 1;
                            if (!isHttpToken(rawToken)) {
                                headersAllowed = false;
                                break;
                            }
                            const token = stringToLowerCase(rawToken);
                            let tokenAllowed = false;
                            for (let i = 0; i < allowHeadersOpt.length; i += 1) {
                                const configured = allowHeadersOpt[i];
                                if (
                                    typeof configured === "string" &&
                                    configured !== "*" &&
                                    stringToLowerCase(configured) === token
                                ) {
                                    tokenAllowed = true;
                                    break;
                                }
                            }
                            // Even without credentials, "*" never covers
                            // `Authorization`: it must be explicitly listed.
                            if (
                                !tokenAllowed &&
                                wildcardHeaders &&
                                token !== "authorization"
                            ) {
                                tokenAllowed = true;
                            }
                            if (!tokenAllowed) {
                                headersAllowed = false;
                            }
                        }
                        if (validTokenCount === 0) {
                            headersAllowed = false;
                        }
                    }
                    if (!methodAllowed || !headersAllowed) {
                        let rejectHeaders = [];
                        if (dynamicOrigin) {
                            rejectHeaders = ensureVaryOrigin(rejectHeaders);
                        }
                        return new HttpResponse(
                            HTTP_RESPONSE_TOKEN,
                            403,
                            rejectHeaders,
                            new makeUint8Array(0),
                        );
                    }
                    let preflightHeaders = [];
                    if (allowedOrigin !== null) {
                        validateHeader("access-control-allow-origin", allowedOrigin);
                        appendOwn(preflightHeaders, ["access-control-allow-origin", allowedOrigin]);
                    }
                    if (dynamicOrigin || (allowedOrigin !== null && allowedOrigin !== "*")) {
                        preflightHeaders = ensureVaryOrigin(preflightHeaders);
                    }
                    if (credentials && allowedOrigin !== null) {
                        appendOwn(preflightHeaders, ["access-control-allow-credentials", "true"]);
                    }
                    if (allowMethodsStr) {
                        appendOwn(preflightHeaders, ["access-control-allow-methods", allowMethodsStr]);
                    }
                    if (allowHeadersStr) {
                        appendOwn(preflightHeaders, ["access-control-allow-headers", allowHeadersStr]);
                    }
                    appendOwn(preflightHeaders, ["access-control-max-age", makeString(maxAge)]);
                    return new HttpResponse(HTTP_RESPONSE_TOKEN, 204, preflightHeaders, new makeUint8Array(0));
                }

                const res = await next(req, ctx);
                const resState = getResponseInternal(res);
                let nextHeaders = resState.headersList;
                if (allowedOrigin !== null) {
                    validateHeader("access-control-allow-origin", allowedOrigin);
                    nextHeaders = replaceOrAppendHeader(
                        nextHeaders,
                        "access-control-allow-origin",
                        allowedOrigin,
                    );
                }
                if (dynamicOrigin || (allowedOrigin !== null && allowedOrigin !== "*")) {
                    nextHeaders = ensureVaryOrigin(nextHeaders);
                }
                if (credentials && allowedOrigin !== null) {
                    nextHeaders = replaceOrAppendHeader(
                        nextHeaders,
                        "access-control-allow-credentials",
                        "true",
                    );
                }
                if (exposeHeadersStr) {
                    nextHeaders = replaceOrAppendHeader(
                        nextHeaders,
                        "access-control-expose-headers",
                        exposeHeadersStr,
                    );
                }
                return new HttpResponse(HTTP_RESPONSE_TOKEN, res.status, nextHeaders, resState.bodyBytes);
            };
        };
    }

    function routerClosedError() {
        const err = new makeError("router is closed");
        defineOwn(err, "code", "VAEL_HTTP_CLOSED", true);
        return err;
    }

    function normalizeGroupPrefix(prefix) {
        if (typeof prefix !== "string" || !stringStartsWith(prefix, "/")) {
            throw new makeTypeError("group prefix must be a string starting with '/'");
        }
        if (stringIncludes(prefix, " ") || stringIncludes(prefix, "?") || stringIncludes(prefix, "#")) {
            throw new makeTypeError("group prefix must not contain whitespace, '?', or '#'");
        }
        if (prefix.length > 1 && stringEndsWith(prefix, "/")) {
            return stringSlice(prefix, 0, prefix.length - 1);
        }
        return prefix;
    }

    function joinPrefixedPattern(prefix, pattern) {
        if (typeof pattern !== "string" || pattern.length === 0) {
            throw new makeTypeError("route pattern must be a non-empty string");
        }
        if (!prefix || prefix === "/") {
            return pattern;
        }
        let methodPrefix = "";
        let rawPath = pattern;
        if (!stringStartsWith(pattern, "/")) {
            const spaceIdx = stringIndexOf(pattern, " ");
            if (spaceIdx <= 0) {
                return pattern;
            }
            methodPrefix = stringSlice(pattern, 0, spaceIdx + 1);
            rawPath = stringSlice(pattern, spaceIdx + 1);
        }
        if (!stringStartsWith(rawPath, "/")) {
            return pattern;
        }
        if (rawPath === "/") {
            return methodPrefix + prefix;
        }
        return methodPrefix + prefix + rawPath;
    }

    class ServeMux {
        #core;
        #prefix;
        #localMiddlewares;
        #pendingRoutes;
        #sealed;

        constructor(core, prefix = "", localMiddlewares = [], pendingRoutes = null) {
            if (core === undefined) {
                const created = unwrap(opRouterCreate());
                const held = {
                    routerRid: created.rid,
                    staticRoots: [],
                };
                this.#core = {
                    routerRid: created.rid,
                    held,
                    staticRoots: held.staticRoots,
                    handlers: [],
                    rootMiddlewares: [],
                    composedDispatch: null,
                };
                this.#prefix = "";
                this.#localMiddlewares = [];
                this.#pendingRoutes = null;
                this.#sealed = false;
                weakMapSet(muxState, this, () => this.#getDispatch());
                if (routerFinalizers) {
                    finalizationRegister(routerFinalizers, this, held, this);
                }
            } else {
                this.#core = core;
                this.#prefix = prefix;
                this.#localMiddlewares = localMiddlewares;
                this.#pendingRoutes = pendingRoutes;
                this.#sealed = false;
            }
        }

        handle(pattern, handler) {
            if (typeof pattern !== "string") {
                throw new makeTypeError("route pattern must be a string");
            }
            if (typeof handler !== "function") {
                throw new makeTypeError("route handler must be a function");
            }
            const fullPattern = joinPrefixedPattern(this.#prefix, pattern);
            if (this.#pendingRoutes !== null) {
                if (this.#sealed) {
                    throw new makeError("cannot add routes to a closed group");
                }
                appendOwn(this.#pendingRoutes, {
                    pattern: fullPattern,
                    handler,
                });
                return this;
            }
            if (this.#core.routerRid === null || this.#core.routerRid === undefined) {
                throw routerClosedError();
            }
            const handlerId = this.#core.handlers.length;
            unwrap(opRouterAdd(this.#core.routerRid, fullPattern, handlerId));
            appendOwn(this.#core.handlers, handler);
            return this;
        }

        #addMethod(method, path, handler) {
            if (typeof path !== "string" || !stringStartsWith(path, "/")) {
                throw new makeTypeError("route path must be a string starting with '/'");
            }
            if (stringIncludes(path, " ")) {
                throw new makeTypeError("route path must not contain spaces");
            }
            return this.handle(`${method} ${path}`, handler);
        }

        get(path, handler) {
            return this.#addMethod("GET", path, handler);
        }

        post(path, handler) {
            return this.#addMethod("POST", path, handler);
        }

        put(path, handler) {
            return this.#addMethod("PUT", path, handler);
        }

        patch(path, handler) {
            return this.#addMethod("PATCH", path, handler);
        }

        delete(path, handler) {
            return this.#addMethod("DELETE", path, handler);
        }

        use() {
            const middlewares = arguments;
            for (let i = 0; i < middlewares.length; i++) {
                if (typeof middlewares[i] !== "function") {
                    throw new makeTypeError("middleware must be a function");
                }
            }
            if (this.#pendingRoutes !== null) {
                if (this.#sealed) {
                    throw new makeError("cannot add middleware to a closed group");
                }
                for (let i = 0; i < middlewares.length; i++) {
                    appendOwn(this.#localMiddlewares, middlewares[i]);
                }
            } else {
                for (let i = 0; i < middlewares.length; i++) {
                    appendOwn(this.#core.rootMiddlewares, middlewares[i]);
                }
                this.#core.composedDispatch = null;
            }
            return this;
        }

        group(prefix, fn) {
            if (typeof fn !== "function") {
                throw new makeTypeError("group callback must be a function");
            }
            const norm = normalizeGroupPrefix(prefix);
            const nextPrefix =
                this.#prefix === "" || this.#prefix === "/"
                    ? norm
                    : norm === "/"
                      ? this.#prefix
                      : this.#prefix + norm;
            const localCopy = [];
            for (let i = 0; i < this.#localMiddlewares.length; i += 1) {
                defineOwn(localCopy, localCopy.length, this.#localMiddlewares[i], true);
            }
            const pending = [];
            const sub = new ServeMux(this.#core, nextPrefix, localCopy, pending);
            fn(sub);
            sub.#sealed = true;

            // Snapshot group middlewares after `fn(sub)` returns so `.use(...)` in any order
            // within the group applies cleanly, and validate `opRouterAdd` before pushing handlers.
            const groupStack = [];
            for (let i = 0; i < localCopy.length; i += 1) {
                defineOwn(groupStack, groupStack.length, localCopy[i], true);
            }
            for (let i = 0; i < pending.length; i++) {
                const entry = pending[i];
                const wrapped =
                    groupStack.length > 0
                        ? composeWithList(groupStack)(entry.handler)
                        : entry.handler;
                if (this.#pendingRoutes !== null) {
                    appendOwn(this.#pendingRoutes, {
                        pattern: entry.pattern,
                        handler: wrapped,
                    });
                } else {
                    if (this.#core.routerRid === null || this.#core.routerRid === undefined) {
                        throw routerClosedError();
                    }
                    const handlerId = this.#core.handlers.length;
                    unwrap(opRouterAdd(this.#core.routerRid, entry.pattern, handlerId));
                    appendOwn(this.#core.handlers, wrapped);
                }
            }
            return this;
        }

        static(urlPrefix, rootDir, options) {
            if (typeof urlPrefix !== "string" || !stringStartsWith(urlPrefix, "/")) {
                throw new makeTypeError("static urlPrefix must be a string starting with '/'");
            }
            if (typeof rootDir !== "string" || rootDir.length === 0) {
                throw new makeTypeError("static rootDir must be a non-empty string");
            }
            if (options !== undefined && (options === null || typeof options !== "object" || arrayIsArray(options))) {
                throw new makeTypeError("static options must be an object");
            }
            let indexFile = "index.html";
            let hasIndex = true;
            const dotfiles = options ? ownField(options, "dotfiles") === true : false;
            const indexOpt = options ? ownField(options, "index") : undefined;
            if (indexOpt !== undefined) {
                if (indexOpt === null) {
                    indexFile = "";
                    hasIndex = false;
                } else if (typeof indexOpt === "string") {
                    indexFile = indexOpt;
                    hasIndex = true;
                } else {
                    throw new makeTypeError("static options.index must be a string or null");
                }
            }
            const openedRoot = unwrap(opStaticOpen(rootDir));
            const rootRid = openedRoot.rid;

            let normPrefix = urlPrefix;
            if (normPrefix.length > 1 && stringEndsWith(normPrefix, "/")) {
                normPrefix = stringSlice(normPrefix, 0, normPrefix.length - 1);
            }

            async function serveStatic(relPath, req) {
                if (!dotfiles && relPath) {
                    const parts = stringSplit(relPath, "/");
                    for (let i = 0; i < parts.length; i++) {
                        if (stringStartsWith(parts[i], ".") && parts[i].length > 1) {
                            throw new HttpError(404, "Not Found");
                        }
                    }
                }
                const headOnly = req.method === "HEAD";
                const reqInternal = weakMapGet(requestState, req);
                const requestRid = reqInternal ? reqInternal.requestRid : -1;
                const ifNoneMatch = req.header("if-none-match") || "";
                const ifModifiedSince = req.header("if-modified-since") || "";
                const rangeHeader = headOnly ? "" : (req.header("range") || "");
                const ifRangeRaw = req.header("if-range");
                const ifRangePresent = ifRangeRaw !== undefined;
                const ifRange = ifRangeRaw || "";
                let staticFlags = 0;
                if (hasIndex) staticFlags |= 1;
                if (dotfiles) staticFlags |= 2;
                if (headOnly) staticFlags |= 4;
                const packedHeaders =
                    ifNoneMatch +
                    "\0" +
                    ifModifiedSince +
                    "\0" +
                    rangeHeader +
                    "\0" +
                    ifRange +
                    "\0" +
                    (ifRangePresent ? "1" : "0");
                const resolved = await opStaticResolve(
                    rootRid,
                    relPath,
                    indexFile,
                    staticFlags,
                    packedHeaders,
                    requestRid,
                );
                if (!resolved || resolved.ok !== true) {
                    const status = resolved && resolved.status ? resolved.status : 404;
                    const msg = resolved && resolved.message ? resolved.message : "Not Found";
                    throw new HttpError(status, msg, resolved ? resolved.code : undefined);
                }
                if (resolved.status === 304) {
                    const headerPairs = [];
                    if (resolved.etag) appendOwn(headerPairs, ["etag", resolved.etag]);
                    if (resolved.lastModified) {
                        appendOwn(headerPairs, ["last-modified", resolved.lastModified]);
                    }
                    appendOwn(headerPairs, ["cache-control", "no-cache"]);
                    return response(null, { status: 304, headers: headerPairs });
                }
                if (resolved.status === 416) {
                    const headerPairs = [
                        ["content-range", resolved.contentRange],
                        ["accept-ranges", "bytes"],
                    ];
                    appendOwn(headerPairs, ["x-content-type-options", "nosniff"]);
                    if (resolved.etag) appendOwn(headerPairs, ["etag", resolved.etag]);
                    if (resolved.lastModified) {
                        appendOwn(headerPairs, ["last-modified", resolved.lastModified]);
                    }
                    return response(null, { status: 416, headers: headerPairs });
                }
                const headerPairs = [
                    ["content-type", resolved.mimeType],
                    ["content-length", makeString(resolved.size)],
                    ["x-content-type-options", "nosniff"],
                    ["accept-ranges", "bytes"],
                ];
                if (resolved.etag) appendOwn(headerPairs, ["etag", resolved.etag]);
                if (resolved.lastModified) {
                    appendOwn(headerPairs, ["last-modified", resolved.lastModified]);
                }
                if (resolved.contentRange) {
                    appendOwn(headerPairs, ["content-range", resolved.contentRange]);
                }
                return createInternalResponse(resolved.status, headerPairs, resolved.body);
            }

            try {
                if (normPrefix === "/") {
                    this.handle("GET /", (req) => serveStatic("", req));
                    this.handle("GET /{path...}", (req) => serveStatic(req.param("path") || "", req));
                } else {
                    this.handle(`GET ${normPrefix}`, (req) => serveStatic("", req));
                    this.handle(`GET ${normPrefix}/{path...}`, (req) =>
                        serveStatic(req.param("path") || "", req),
                    );
                }
                appendOwn(this.#core.staticRoots, rootRid);
            } catch (err) {
                try {
                    opStaticClose(rootRid);
                } catch {
                    // Best-effort cleanup of the opened root.
                }
                throw err;
            }
            return this;
        }

        close() {
            if (
                this.#pendingRoutes === null &&
                this.#core &&
                this.#core.routerRid !== null &&
                this.#core.routerRid !== undefined
            ) {
                const routerRid = this.#core.routerRid;
                this.#core.routerRid = null;
                if (this.#core.held) {
                    this.#core.held.routerRid = null;
                }
                try {
                    opRouterClose(routerRid);
                } catch {
                    // Already closed.
                }
                const roots = this.#core.staticRoots;
                for (let i = 0; i < roots.length; i += 1) {
                    const rootRid = roots[i];
                    if (rootRid !== null && rootRid !== undefined) {
                        defineOwn(roots, i, null, true);
                        try {
                            opStaticClose(rootRid);
                        } catch {
                            // Already closed.
                        }
                    }
                }
                if (routerFinalizers) {
                    finalizationUnregister(routerFinalizers, this);
                }
            }
        }

        [symbolDispose]() {
            this.close();
        }

        async #dispatchCore(req, ctx) {
            if (ctx.routeStatus === 404) {
                return errorToResponse(notFound(), req);
            }
            if (ctx.routeStatus === 405) {
                return errorToResponse(methodNotAllowed(ctx.allow), req);
            }
            if (ctx.routeStatus === 400) {
                return errorToResponse(
                    new HttpError(400, "Bad Request", ctx.code || "VAEL_HTTP_INVALID_PATH"),
                    req,
                );
            }
            const handler = this.#core.handlers[ctx.handlerId];
            try {
                const result = await handler(req, ctx);
                return await normalizeHandlerResponse(result, ctx);
            } catch (err) {
                if (err instanceof HttpError) {
                    return errorToResponse(err, req);
                }
                throw err;
            }
        }

        #getDispatch() {
            if (!this.#core.composedDispatch) {
                const base = (req, ctx) => this.#dispatchCore(req, ctx);
                const composed =
                    this.#core.rootMiddlewares.length > 0
                        ? composeWithList(this.#core.rootMiddlewares)(base)
                        : base;
                this.#core.composedDispatch = async (req, ctx) => {
                    if (this.#core.routerRid === null || this.#core.routerRid === undefined) {
                        throw routerClosedError();
                    }
                    const matched = opRouterMatch(this.#core.routerRid, req.method, req.path);
                    if (!matched) {
                        throw routerClosedError();
                    }
                    if (matched.ok === false) {
                        if (matched.code === "VAEL_HTTP_CLOSED") {
                            throw routerClosedError();
                        }
                        throwFailure(matched);
                    }
                    const limit = weakMapGet(contextLimits, ctx);
                    if (
                        matched.status === 400 ||
                        matched.status === 404 ||
                        matched.status === 405
                    ) {
                        const routedCtx = {
                            params: req.params,
                            state: ctx.state,
                            remoteAddr: req.remoteAddr,
                            routeStatus: matched.status,
                            allow: matched.allow,
                            code: matched.code,
                        };
                        if (typeof limit === "number" && limit > 0) {
                            weakMapSet(contextLimits, routedCtx, limit);
                        }
                        const routedShutdown = weakMapGet(contextShutdowns, ctx);
                        if (routedShutdown) {
                            weakMapSet(contextShutdowns, routedCtx, routedShutdown);
                        }
                        weakMapSet(contextRequestMethods, routedCtx, req.method);
                        const routedRid = weakMapGet(contextRequestRids, ctx);
                        if (typeof routedRid === "number") {
                            weakMapSet(contextRequestRids, routedCtx, routedRid);
                        }
                        return composed(req, routedCtx);
                    }
                    const paramsRecord = buildSafeRecord(matched.params || []);
                    const originalState = weakMapGet(requestState, req);
                    const boundReq = new HttpRequest({
                        method: req.method,
                        url: req.url,
                        path: req.path,
                        query: req.query,
                        headersRecord: req.headers,
                        paramsRecord,
                        cookiesRecord: req.cookies,
                        bodyBytes: originalState ? originalState.bodyBytes : req.bodyBytes(),
                        rawHeaders: originalState ? originalState.rawHeaders : [],
                        remoteAddr: req.remoteAddr,
                        requestRid: originalState ? originalState.requestRid : -1,
                    });
                    const routedCtx = {
                        params: paramsRecord,
                        state: ctx.state,
                        remoteAddr: req.remoteAddr,
                        handlerId: matched.handlerId,
                    };
                    if (typeof limit === "number" && limit > 0) {
                        weakMapSet(contextLimits, routedCtx, limit);
                    }
                    const routedShutdown = weakMapGet(contextShutdowns, ctx);
                    if (routedShutdown) {
                        weakMapSet(contextShutdowns, routedCtx, routedShutdown);
                    }
                    weakMapSet(contextRequestMethods, routedCtx, req.method);
                    const routedRid = weakMapGet(contextRequestRids, ctx);
                    if (typeof routedRid === "number") {
                        weakMapSet(contextRequestRids, routedCtx, routedRid);
                    }
                    return composed(boundReq, routedCtx);
                };
            }
            return this.#core.composedDispatch;
        }

        async fetch(input, init) {
            let url;
            let method = "GET";
            let headersInit;
            let bodyInit;
            let remoteAddr = "127.0.0.1:0";
            let fetchTimeoutMs;
            let fetchSignal;

            if (typeof input === "string") {
                url = input;
            } else if (input !== null && typeof input === "object" && !arrayIsArray(input)) {
                const inputUrl = ownField(input, "url");
                if (typeof inputUrl !== "string" || inputUrl.length === 0) {
                    throw new makeTypeError("FetchInput.url must be a non-empty string");
                }
                url = inputUrl;
                const m = ownField(input, "method");
                const h = ownField(input, "headers");
                const b = ownField(input, "body");
                const r = ownField(input, "remoteAddr");
                const t = ownField(input, "timeoutMs");
                const s = ownField(input, "signal");
                if (m !== undefined) method = m;
                if (h !== undefined) headersInit = h;
                if (b !== undefined) bodyInit = b;
                if (r !== undefined) remoteAddr = r;
                if (t !== undefined) fetchTimeoutMs = t;
                if (s !== undefined) fetchSignal = s;
            } else {
                throw new makeTypeError("fetch input must be a URL path string or FetchInput object");
            }

            if (init !== undefined) {
                if (init === null || typeof init !== "object" || arrayIsArray(init)) {
                    throw new makeTypeError("FetchInit must be an object");
                }
                const m = ownField(init, "method");
                const h = ownField(init, "headers");
                const b = ownField(init, "body");
                const r = ownField(init, "remoteAddr");
                const t = ownField(init, "timeoutMs");
                const s = ownField(init, "signal");
                if (m !== undefined) method = m;
                if (h !== undefined) headersInit = h;
                if (b !== undefined) bodyInit = b;
                if (r !== undefined) remoteAddr = r;
                if (t !== undefined) fetchTimeoutMs = t;
                if (s !== undefined) fetchSignal = s;
            }

            if (typeof method !== "string" || method.length === 0) {
                throw new makeTypeError("request method must be a non-empty string");
            }
            if (!stringStartsWith(url, "/")) {
                throw new makeTypeError("fetch input URL path must start with '/'");
            }
            if (typeof remoteAddr !== "string") {
                throw new makeTypeError("remoteAddr must be a string");
            }

            const headersList = normalizeHeadersInput(headersInit);
            let bodyBytes;
            if (bodyInit === undefined || bodyInit === null) {
                bodyBytes = new makeUint8Array(0);
            } else if (typeof bodyInit === "string") {
                bodyBytes = encodeUtf8(bodyInit);
            } else {
                bodyBytes = copyBytes(bodyInit);
            }

            if (fetchTimeoutMs === undefined) fetchTimeoutMs = 30000;
            if (!isInteger(fetchTimeoutMs) || fetchTimeoutMs < 1 || fetchTimeoutMs > 600000) {
                throw new makeRangeError(
                    "fetch timeoutMs must be an integer between 1 and 600000",
                );
            }
            if (fetchSignal !== undefined) {
                if (
                    fetchSignal === null ||
                    typeof fetchSignal !== "object" ||
                    typeof fetchSignal.addEventListener !== "function"
                ) {
                    throw new makeTypeError("fetch signal must be an AbortSignal-like object");
                }
                if (fetchSignal.aborted) {
                    const abortError = makeError("fetch aborted");
                    abortError.name = "AbortError";
                    throw abortError;
                }
            }
            // Local cancellation registry with a bounded absolute
            // deadline: a stalled `ReadableStream` returned via
            // `mux.fetch()` races this deadline (and `signal`) in the
            // Web `Response` read loop instead of holding the shared
            // buffer budget indefinitely.
            const fetchRegistry = {
                triggered: false,
                hooks: new makeSet(),
                deadlineAt: monotonicNow() + fetchTimeoutMs,
                responseTimeoutMs: fetchTimeoutMs,
            };
            const triggerFetchCancel = () => {
                if (fetchRegistry.triggered) return;
                fetchRegistry.triggered = true;
                const hooks = snapshotSet(fetchRegistry.hooks);
                for (let i = 0; i < hooks.length; i += 1) {
                    try {
                        hooks[i]();
                    } catch {
                        // Best-effort abort hook.
                    }
                }
            };
            const onFetchAbort = triggerFetchCancel;
            // Live aborted-state probe (safe own/live read, never
            // throws): used for the setup-window rechecks below so
            // an abort fired between the initial `aborted` check
            // and listener attachment is never lost.
            const fetchSignalIsAborted = () => {
                if (fetchSignal === undefined) return false;
                try {
                    return fetchSignal.aborted === true;
                } catch {
                    return false;
                }
            };
            // The signal listener is attached INSIDE the try/finally
            // below (see the `try` opening after `dispatchTimer`), so a
            // throw anywhere in middleware/dispatch setup always
            // removes it in `finally`.

            const split = splitUrlTarget(url);
            const dispatch = this.#getDispatch();
            let req;
            let dispatchTimer = null;
            let dispatchAbortHook = null;
            try {
                if (fetchSignal !== undefined) {
                    try {
                        fetchSignal.addEventListener("abort", onFetchAbort, { once: true });
                    } catch {
                        // Best-effort registration; timeout still bounds.
                    }
                    // Setup-window recheck, IMMEDIATELY after
                    // attaching: an abort fired after the initial
                    // `aborted` check above and before this listener
                    // attached (e.g. during dispatch/middleware
                    // construction) would never reach `onFetchAbort`
                    // and would leave the registry flag unset.
                    // Trigger synchronously off the live signal now.
                    if (fetchSignalIsAborted()) {
                        onFetchAbort();
                    }
                }
                req = buildHttpRequest(
                    {
                        method: stringToUpperCase(stringTrim(method)),
                        url,
                        path: split.path,
                        headers: headersList,
                        body: bodyBytes,
                        remoteAddr,
                    },
                    [],
                );
                const ctx = {
                    params: req.params,
                    state: objectCreate(null),
                    remoteAddr: req.remoteAddr,
                };
                weakMapSet(contextLimits, ctx, DEFAULT_MAX_BODY_BYTES);
                weakMapSet(contextShutdowns, ctx, fetchRegistry);
                // Race the ENTIRE handler/middleware dispatch (plus
                // response normalization) against the absolute
                // `timeoutMs` deadline and the abort signal: a
                // stalled async handler or middleware that never
                // reaches a body read must not hang `mux.fetch()`
                // indefinitely. The same registry trigger cancels
                // any in-flight streaming read; a flow settling
                // after the race already rejected releases its
                // drain charge immediately (late-release handler).
                //
                // The abort hook is registered BEFORE `dispatch` is
                // invoked (plus an immediate triggered recheck after
                // registration), so a synchronous abort inside the
                // handler always rejects `fetch()` promptly instead
                // of racing a not-yet-registered hook.
                let rejectDispatch = null;
                let settleDispatchResolve = null;
                let settleDispatchReject = null;
                dispatchAbortHook = () => {
                    if (rejectDispatch === null) return;
                    const reject = rejectDispatch;
                    rejectDispatch = null;
                    const aborted = fetchSignalIsAborted();
                    if (aborted) {
                        const abortError = makeRangeError("ServeMux.fetch aborted");
                        abortError.name = "AbortError";
                        reject(abortError);
                    } else {
                        reject(makeRangeError("ServeMux.fetch timed out"));
                    }
                };
                const racedDispatch = new makePromise((resolve, reject) => {
                    let done = false;
                    const finish = (settle, value) => {
                        if (done) return;
                        done = true;
                        if (dispatchTimer !== null && clearTimer !== null) {
                            try { clearTimer(dispatchTimer); } catch { /* best-effort */ }
                            dispatchTimer = null;
                        }
                        settle(value);
                    };
                    settleDispatchResolve = (value) => finish(resolve, value);
                    settleDispatchReject = (err) => finish(reject, err);
                    rejectDispatch = (err) => finish(reject, err);
                    const remainingMs = fetchRegistry.deadlineAt - monotonicNow();
                    if (remainingMs <= 0) {
                        finish(reject, makeRangeError("ServeMux.fetch timed out"));
                        return;
                    }
                    if (setTimer !== null) {
                        dispatchTimer = setTimer(triggerFetchCancel, Math.max(0, mathCeil(remainingMs)));
                    }
                });
                if (setAdd !== null) {
                    try {
                        setAdd(fetchRegistry.hooks, dispatchAbortHook);
                    } catch {
                        // Best-effort registration; deadline still bounds.
                    }
                }
                // Cancellation may have fired during setup, before the
                // hook existed: reject immediately off BOTH the
                // registry flag and the live signal state, before
                // dispatch is invoked below. When already aborted,
                // `dispatch(...)` is NEVER called (zero handler side
                // effects after cancellation): the flow stays pending
                // forever and only the already-rejected raced promise
                // above settles `fetch()`.
                // Read `fetchRegistry.triggered` AFTER
                // `fetchSignalIsAborted()`: a custom `signal.aborted`
                // getter may synchronously fire the abort hook
                // (setting `triggered`) and still return `false` —
                // the post-call re-read makes `setupAborted` true
                // regardless, so `dispatch` is never invoked.
                const signalAbortedNow = fetchSignalIsAborted();
                const setupAborted = signalAbortedNow || fetchRegistry.triggered;
                if (setupAborted) {
                    triggerFetchCancel();
                    try {
                        dispatchAbortHook();
                    } catch {
                        // The `done` guard in `finish` settles exactly once.
                    }
                }
                const dispatchFlow = setupAborted
                    ? new makePromise(() => {})
                    : (async () =>
                        normalizeHandlerResponse(await dispatch(req, ctx), ctx))();
                promiseThen(
                    dispatchFlow,
                    (value) => {
                        if (settleDispatchResolve === null || settleDispatchReject === null) return;
                        // Recheck the deadline/cancellation on late
                        // resolution: a completion landing after expiry
                        // must not win merely because the timer callback
                        // has not fired yet.
                        if (fetchRegistry.triggered || fetchSignalIsAborted() || monotonicNow() >= fetchRegistry.deadlineAt) {
                            const aborted = fetchSignalIsAborted();
                            if (aborted) {
                                const abortError = makeRangeError("ServeMux.fetch aborted");
                                abortError.name = "AbortError";
                                settleDispatchReject(abortError);
                            } else {
                                settleDispatchReject(makeRangeError("ServeMux.fetch timed out"));
                            }
                            return;
                        }
                        settleDispatchResolve(value);
                    },
                    (err) => {
                        if (settleDispatchReject !== null) settleDispatchReject(err);
                    },
                );
                promiseThen(
                    dispatchFlow,
                    (value) => {
                        releaseResponseBufferCharge(value);
                    },
                    () => {},
                );
                const res = await racedDispatch;
                // Terminal handoff to the caller: release any
                // transferred Web `Response` drain charge now.
                releaseResponseBufferCharge(res);
                return res;
            } catch (err) {
                if (err instanceof HttpError) {
                    return errorToResponse(err, req);
                }
                throw err;
            } finally {
                if (dispatchAbortHook !== null && setDelete !== null) {
                    try {
                        setDelete(fetchRegistry.hooks, dispatchAbortHook);
                    } catch {
                        // Best-effort cleanup.
                    }
                }
                if (dispatchTimer !== null && clearTimer !== null) {
                    try {
                        clearTimer(dispatchTimer);
                    } catch {
                        // Best-effort cleanup.
                    }
                    dispatchTimer = null;
                }
                if (fetchSignal !== undefined) {
                    // The property LOOKUP is inside the try too: a
                    // throwing `removeEventListener` getter must
                    // never skip this cleanup or mask the handler's
                    // return value / thrown error.
                    try {
                        if (typeof fetchSignal.removeEventListener === "function") {
                            fetchSignal.removeEventListener("abort", onFetchAbort);
                        }
                    } catch {
                        // Best-effort cleanup.
                    }
                }
            }
        }
    }

    function createRouter() {
        return new ServeMux();
    }

    function serve(optionsOrHandler, maybeHandler) {
        let options;
        let handlerOrMux;
        if (arguments.length === 1) {
            if (typeof optionsOrHandler === "function" || weakMapHas(muxState, optionsOrHandler)) {
                options = objectCreate(null);
                handlerOrMux = optionsOrHandler;
            } else {
                throw new makeTypeError("serve requires a Handler function or ServeMux instance");
            }
        } else {
            if (optionsOrHandler === undefined) {
                options = objectCreate(null);
            } else if (
                optionsOrHandler === null ||
                typeof optionsOrHandler !== "object" ||
                arrayIsArray(optionsOrHandler)
            ) {
                throw new makeTypeError("serve options must be an object");
            } else {
                options = optionsOrHandler;
            }
            handlerOrMux = maybeHandler;
        }

        const hostOpt = ownField(options, "host");
        const portOpt = ownField(options, "port");
        const maxBodyOpt = ownField(options, "maxBodyBytes");
        const aggregateOpt = ownField(options, "maxAggregateBodyBytes");
        const writeTimeoutOpt = ownField(options, "writeTimeoutMs");
        const signal = ownField(options, "signal");
        const onError = ownField(options, "onError");
        const shutdownOpt = ownField(options, "shutdownTimeoutMs");
        const shutdownTimeoutMs =
            shutdownOpt === undefined ? 5000 : shutdownOpt;
        if (onError !== undefined && typeof onError !== "function") {
            throw new makeTypeError("options.onError must be a function");
        }
        // Reject timer delays past the signed 32-bit ceiling
        // (`node:timers` semantics): `setTimeout` would clamp an
        // accepted larger value and fire the shutdown deadline
        // almost immediately instead of honouring it.
        if (
            !isInteger(shutdownTimeoutMs) ||
            shutdownTimeoutMs < 0 ||
            shutdownTimeoutMs > 2147483647
        ) {
            throw new makeRangeError(
                "options.shutdownTimeoutMs must be an integer between 0 and 2147483647",
            );
        }

        const host = hostOpt !== undefined ? hostOpt : "127.0.0.1";
        const port = portOpt !== undefined ? portOpt : 8080;
        const maxBodyBytes = maxBodyOpt !== undefined ? maxBodyOpt : DEFAULT_MAX_BODY_BYTES;
        const maxAggregateBodyBytes =
            aggregateOpt !== undefined ? aggregateOpt : 64 * 1024 * 1024;
        const writeTimeoutMs = writeTimeoutOpt !== undefined ? writeTimeoutOpt : 30000;
        if (
            !isInteger(maxAggregateBodyBytes) ||
            maxAggregateBodyBytes < 1 ||
            maxAggregateBodyBytes > 256 * 1024 * 1024
        ) {
            throw new makeRangeError("options.maxAggregateBodyBytes is out of range");
        }
        if (!isInteger(writeTimeoutMs) || writeTimeoutMs < 1 || writeTimeoutMs > 600000) {
            throw new makeRangeError(
                "options.writeTimeoutMs must be an integer between 1 and 600000",
            );
        }

        if (signal !== undefined) {
            if (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function") {
                throw new makeTypeError("options.signal must be an AbortSignal-like object");
            }
        }

        let dispatchFn;
        if (typeof handlerOrMux === "function") {
            dispatchFn = handlerOrMux;
        } else if (weakMapHas(muxState, handlerOrMux)) {
            dispatchFn = weakMapGet(muxState, handlerOrMux)();
        } else {
            throw new makeTypeError("serve requires a Handler function or ServeMux instance");
        }

        const bound = unwrap(
            opListen(host, port, maxBodyBytes, maxAggregateBodyBytes, writeTimeoutMs),
        );
        const serverRid = bound.serverRid;
        let closed = false;
        let closingPromise = null;
        let stopAcceptPromise = null;
        let drainPromise = null;
        let shutdownTimer = null;
        let shutdownDeadlineAt = null;
        const inFlight = new makeSet();
        // Per-server shutdown abort-hook registry: each in-flight Web
        // `Response` read registers ONE lightweight cancel callback
        // before reading and unregisters it in `finally` when the read
        // completes — completed reads leave zero references here (no
        // permanent reactions accumulate on a long-lived promise).
        // `beginShutdown` invokes the currently-registered hooks once.
        const serverShutdownRegistry = {
            triggered: false,
            hooks: new makeSet(),
            // Absolute monotonic drain deadline once `beginShutdown`
            // runs, and the per-response streaming-read timeout (the
            // server's `writeTimeoutMs`): streaming Web `Response`
            // reads race BOTH the shutdown hooks and this timeout, so
            // a stalled stream is cancelled (reader.cancel()) and its
            // request slot released instead of hanging until close.
            deadlineAt: null,
            responseTimeoutMs: writeTimeoutMs,
        };
        const controller = { serverRid };

        function detachSignal() {
            if (signal && typeof signal.removeEventListener === "function") {
                try {
                    signal.removeEventListener("abort", onAbort);
                } catch {
                    // Best-effort cleanup on hostile signal objects.
                }
            }
        }

        function unregisterFinalizer() {
            if (serverFinalizers) {
                try {
                    finalizationUnregister(serverFinalizers, controller);
                } catch {
                    // Best-effort unregister.
                }
            }
        }

        function onAbort() {
            void close();
        }

        function abortRequests(tasks) {
            for (let i = 0; i < tasks.length; i += 1) {
                const task = tasks[i];
                const rid = weakMapGet(taskReqIds, task);
                if (typeof rid === "number" && rid >= 0) {
                    try {
                        opAbortRequest(rid);
                    } catch {
                        // Best-effort force-close of timed-out request slots.
                    }
                }
            }
        }


        function clearShutdownTimer() {
            if (shutdownTimer !== null) {
                if (clearTimer !== null) {
                    clearTimer(shutdownTimer);
                }
                shutdownTimer = null;
            }
        }

        function remainingShutdownMs() {
            if (shutdownDeadlineAt === null) {
                return shutdownTimeoutMs;
            }
            return Math.max(0, mathCeil(shutdownDeadlineAt - monotonicNow()));
        }

        function startDrain(remainingMs) {
            if (drainPromise === null) {
                const budgetMs =
                    remainingMs === undefined ? remainingShutdownMs() : remainingMs;
                drainPromise = (async () => {
                    try {
                        await opDrain(serverRid, budgetMs);
                    } catch {
                        // Native drain is best effort.
                    }
                })();
            }
            return drainPromise;
        }

        // Flush reserve INSIDE the shared deadline, retained only as
        // the drain-start lead time below: in-flight requests are
        // NOT aborted at `deadlineAt - reserve`. A handler whose
        // (buffered) response completes before the ACTUAL drain
        // deadline — including inside this reserve window — must be
        // allowed to flush its own response instead of being
        // prematurely force-aborted with a generated 503. Aborts
        // happen at the deadline itself (`onShutdownDeadline` is
        // armed for the full `shutdownTimeoutMs`).
        const abortFlushReserveMs =
            shutdownTimeoutMs <= 0 ? 0 : Math.min(100, Math.floor(shutdownTimeoutMs / 4));

        function onShutdownDeadline() {
            shutdownTimer = null;
            abortRequests(snapshotSet(inFlight));
            startDrain(remainingShutdownMs());
        }

        // ONE shared shutdown: stop accepting immediately, arm a single
        // `shutdownTimeoutMs` deadline, and drive the native drain
        // unconditionally (asynchronously). Both `close()` and `finished`
        // settle within that deadline even when a handler hangs or an
        // external close() arrives mid-handler: Hyper's graceful shutdown
        // lets an in-flight handler that merely *called* close() finish
        // returning its response, while a handler that *awaits* close() (or
        // stalls) is force-aborted at the shared deadline. There is no
        // per-dispatch mutable state to defer the drain on.
        function beginShutdown() {
            if (closingPromise !== null) {
                return closingPromise;
            }
            closed = true;
            if (!serverShutdownRegistry.triggered) {
                serverShutdownRegistry.triggered = true;
                const hooks = snapshotSet(serverShutdownRegistry.hooks);
                for (let i = 0; i < hooks.length; i += 1) {
                    try {
                        hooks[i]();
                    } catch {
                        // Best-effort abort hook.
                    }
                }
            }
            detachSignal();
            // ONE absolute deadline computed FIRST, covering BOTH
            // stop-accept and drain: a slow `opStopAccept` runs inside the
            // same `shutdownTimeoutMs` budget and can never push `close()`
            // or `finished` past it.
            const deadlineAt = monotonicNow() + shutdownTimeoutMs;
            serverShutdownRegistry.deadlineAt = deadlineAt;
            if (shutdownDeadlineAt === null) {
                shutdownDeadlineAt = deadlineAt;
                if (setTimer !== null) {
                    // Arm at the ACTUAL deadline, not
                    // `deadlineAt - abortFlushReserveMs`: handlers
                    // completing inside the reserve window flush
                    // their own buffered responses (see above).
                    shutdownTimer = setTimer(
                        onShutdownDeadline,
                        Math.max(0, shutdownTimeoutMs),
                    );
                }
            }
            if (stopAcceptPromise === null) {
                stopAcceptPromise = opStopAccept(serverRid, remainingShutdownMs());
            }
            closingPromise = (async () => {
                // Bounded by the shared deadline, not awaited unbounded.
                await settleWithin([stopAcceptPromise], remainingShutdownMs());
                startDrain(Math.max(0, mathCeil(deadlineAt - monotonicNow())));
                const tasks = snapshotSet(inFlight);
                if (tasks.length > 0) {
                    // Full remaining budget (no reserve subtraction):
                    // a task completing before the actual deadline
                    // sends its own response; only tasks still pending
                    // AT the deadline are force-aborted below.
                    const settled = await settleWithin(
                        tasks,
                        Math.max(0, remainingShutdownMs()),
                    );
                    if (!settled) {
                        abortRequests(tasks);
                    }
                }
                await settleWithin([startDrain(remainingShutdownMs())], remainingShutdownMs());
                clearShutdownTimer();
                shutdownDeadlineAt = null;
                unregisterFinalizer();
            })();
            return closingPromise;
        }

        function close() {
            return beginShutdown();
        }

        async function dispatchOne(reqRid) {
            let responded = false;
            // Set once this dispatch's `finally` cleanup has run
            // (normal completion, or the `settleWithin` bound on the
            // `onError` flow elapsed and cleanup proceeded without
            // it). A detached `onError` flow settling afterwards
            // checks this and releases its charge immediately
            // instead of appending to the already-cleaned list.
            let dispatchSettled = false;
            // Web `Response` drains materialized for this request
            // stay charged until this finally (after the reply is
            // admitted or an error path completes), on EVERY exit.
            const chargedResponses = [];
            function sendReply(status, headersList, bodyBytes) {
                if (responded) return;
                const res = opRespond(reqRid, status, headersList, bodyBytes);
                if (!res || res.ok !== true) {
                    throwFailure(res || { name: "Error", message: "opRespond failed" });
                }
                responded = true;
            }

            let req;
            let ctx;
            try {
                const raw = unwrap(opTakeRequest(reqRid));
                req = buildHttpRequest(raw, [], reqRid);
                ctx = {
                    params: req.params,
                    state: objectCreate(null),
                    remoteAddr: req.remoteAddr,
                };
                weakMapSet(contextLimits, ctx, maxBodyBytes);
                weakMapSet(contextShutdowns, ctx, serverShutdownRegistry);
                weakMapSet(contextRequestMethods, ctx, req.method);
                weakMapSet(contextRequestRids, ctx, reqRid);
                let res = await dispatchFn(req, ctx);
                res = await normalizeHandlerResponse(res, ctx, maxBodyBytes);
                appendOwn(chargedResponses, res);
                const resState = getResponseInternal(res);
                sendReply(res.status, resState.headersList, resState.bodyBytes);
            } catch (err) {
                if (!responded && err instanceof HttpError) {
                    try {
                        const fallback = errorToResponse(err, req);
                        const fbState = getResponseInternal(fallback);
                        sendReply(fallback.status, fbState.headersList, fbState.bodyBytes);
                    } catch {
                        // Fall through to finally safety reply.
                    }
                } else if (!responded) {
                    if (isClientDisconnect(err, reqRid)) {
                        // The client is already gone and cannot receive
                        // an error response: do NOT invoke user
                        // `onError` (and never wait on it). The
                        // `finally` below releases the request slot
                        // and every charge immediately; its
                        // last-resort respond is a best-effort no-op
                        // on the dead socket.
                    } else {
                        if (onError) {
                            try {
                                // Bound the user `onError` flow: the
                                // request slot (and this dispatch task)
                                // must release promptly even if `onError`
                                // never settles. The flow is raced against
                                // the remaining shutdown budget (or
                                // `writeTimeoutMs` outside shutdown) and
                                // detached afterwards — its late settlement
                                // is swallowed and can no longer send.
                                const onErrorFlow = (async () => {
                                    const custom = await onError(err, req);
                                    if (custom && responded) {
                                        // Late settlement: fallback
                                        // cleanup already responded
                                        // (the bounded wait above
                                        // timed this flow out). The
                                        // custom response can never
                                        // be sent now, but its buffer
                                        // charge must STILL be
                                        // released and any streaming
                                        // body cancelled before
                                        // returning — never gated
                                        // behind `!responded`.
                                        // Inspect FIRST: a buffered
                                        // (or null/unusable) native
                                        // body must NOT be touched via
                                        // `custom.body`, whose getter
                                        // would materialize an
                                        // unbudgeted stream copy of
                                        // the buffered bytes — just
                                        // release the charge. Only a
                                        // live stream (or a foreign
                                        // body the inspector cannot
                                        // classify) is cancelled.
                                        // Brand-check FIRST: an
                                        // internal `HttpResponse` is
                                        // buffered — ONLY release its
                                        // charge, NEVER touch
                                        // `custom.body` (its getter
                                        // would materialize state and
                                        // the inspector would throw on
                                        // the foreign brand anyway).
                                        let internalCustom = null;
                                        try {
                                            internalCustom = getResponseInternal(custom);
                                        } catch {
                                            internalCustom = null;
                                        }
                                        if (internalCustom) {
                                            releaseResponseBufferCharge(custom);
                                            return;
                                        }
                                        let inspectedCustom = null;
                                        if (httpInspectWebResponseBody) {
                                            try {
                                                inspectedCustom = httpInspectWebResponseBody(custom);
                                            } catch {
                                                inspectedCustom = null;
                                            }
                                        }
                                        if (inspectedCustom && inspectedCustom.kind === "stream") {
                                            cancelWebResponseBodyBestEffort(custom, inspectedCustom.stream);
                                        } else if (inspectedCustom && inspectedCustom.kind === "unusable"
                                            && hasOwn(inspectedCustom, "hasUnlockedStream")
                                            && inspectedCustom.hasUnlockedStream === true
                                            && hasOwn(inspectedCustom, "stream")
                                            && inspectedCustom.stream) {
                                            // Disturbed-but-unlocked
                                            // open stream: still cancel
                                            // it via the pristine
                                            // cancel so the producer
                                            // stops, without touching
                                            // `.body`.
                                            cancelWebResponseBodyBestEffort(custom, inspectedCustom.stream);
                                        } else if (!inspectedCustom) {
                                            cancelWebResponseBodyBestEffort(custom, null);
                                        }
                                        releaseResponseBufferCharge(custom);
                                        return;
                                    }
                                    if (custom && !responded) {
                                        if (dispatchSettled) {
                                            // Already-normalized responses
                                            // carry their charge on the
                                            // wrapper itself: release it
                                            // here too, not only after a
                                            // fresh normalization below.
                                            releaseResponseBufferCharge(custom);
                                            return;
                                        }
                                        const coerced = await normalizeHandlerResponse(
                                            custom,
                                            ctx,
                                            maxBodyBytes,
                                        );
                                        if (dispatchSettled) {
                                            // Normalization settled AFTER
                                            // `settleWithin` timed out and
                                            // cleanup already ran: release
                                            // this charge right here instead
                                            // of appending it to the
                                            // already-cleaned list.
                                            releaseResponseBufferCharge(coerced);
                                            return;
                                        }
                                        appendOwn(chargedResponses, coerced);
                                        const customState = getResponseInternal(coerced);
                                        sendReply(
                                            coerced.status,
                                            customState.headersList,
                                            customState.bodyBytes,
                                        );
                                    }
                                })();
                                promiseThen(onErrorFlow, () => {}, () => {});
                                const boundMs =
                                    shutdownDeadlineAt !== null
                                        ? remainingShutdownMs()
                                        : writeTimeoutMs;
                                await settleWithin([onErrorFlow], boundMs);
                            } catch {
                                // Fall through to the default error response.
                            }
                        }
                        if (!responded) {
                            try {
                                const fallback = internalServerErrorResponse(req);
                                const fbState = getResponseInternal(fallback);
                                sendReply(
                                    fallback.status,
                                    fbState.headersList,
                                    fbState.bodyBytes,
                                );
                            } catch {
                                // Fall through to finally safety reply.
                            }
                        }
                    }
                }
            } finally {
                dispatchSettled = true;
                if (!responded) {
                    try {
                        opRespond(
                            reqRid,
                            500,
                            [["content-type", "text/plain; charset=utf-8"]],
                            "Internal Server Error",
                        );
                    } catch {
                        // Last-resort guard.
                    }
                    responded = true;
                }
                // Native handoff (or error completion) is done:
                // release every transferred drain charge for this
                // request, including responses built on error paths.
                for (let ci = 0; ci < chargedResponses.length; ci += 1) {
                    releaseResponseBufferCharge(chargedResponses[ci]);
                }
            }
        }

        const finished = (async () => {
            try {
                while (!closed) {
                    const reqRid = await opNextRequest(serverRid);
                    if (reqRid < 0) {
                        break;
                    }
                    const task = (async () => {
                        await promiseResolve();
                        await dispatchOne(reqRid);
                    })();
                    weakMapSet(taskReqIds, task, reqRid);
                    setAdd(inFlight, task);
                    const cleanup = () => {
                        setDelete(inFlight, task);
                    };
                    promiseThen(task, cleanup, cleanup);
                }
            } finally {
                await beginShutdown();
            }
        })();
        defineOwn(controller, "finished", finished, true);

        defineOwn(controller, "close", close, true);

        try {
            if (signal) {
                if (signal.aborted) {
                    void close();
                } else {
                    signal.addEventListener("abort", onAbort, { once: true });
                }
            }
        } catch (err) {
            void close();
            throw err;
        }

        const server = {
            host: bound.host,
            port: bound.port,
            addr: bound.addr,
            url: bound.url,
            close: () => controller.close(),
            finished: controller.finished,
        };
        if (symbolAsyncDispose) {
            defineProperty(server, symbolAsyncDispose, {
                __proto__: null,
                value: () => controller.close(),
                enumerable: false,
                configurable: true,
                writable: false,
            });
        }
        if (serverFinalizers) {
            finalizationRegister(serverFinalizers, server, serverRid, controller);
        }
        return freeze(server);
    }

    // True when `err` is the client-cancelled body-drain failure, or
    // the native request state reports the peer gone (including the
    // connection-level peer-closed flag installed with the request).
    function isClientDisconnect(err, reqRid) {
        // Private WeakSet brand only — never public `err.message` text,
        // which user code can forge to impersonate a disconnect.
        if (isBrandedClientDisconnect(err)) {
            return true;
        }
        if (
            typeof reqRid === "number" &&
            reqRid >= 0 &&
            typeof opIsDisconnected === "function"
        ) {
            try {
                return opIsDisconnected(reqRid) === true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function settleWithin(tasks, timeoutMs) {
        if (!tasks || tasks.length === 0) {
            return promiseResolve(true);
        }
        return new makePromise((resolve) => {
            let done = false;
            let timer = null;
            const finish = (ok) => {
                if (done) return;
                done = true;
                if (ok && timer !== null && clearTimer !== null) {
                    clearTimer(timer);
                }
                resolve(ok);
            };
            if (setTimer !== null) {
                timer = setTimer(() => finish(false), timeoutMs);
            }
            let remaining = tasks.length;
            const onOneSettled = () => {
                remaining -= 1;
                if (remaining <= 0) {
                    finish(true);
                }
            };
            for (let i = 0; i < tasks.length; i += 1) {
                promiseThen(tasks[i], onOneSettled, onOneSettled);
            }
        });
    }

    return freeze({
        HttpError,
        HttpRequest,
        HttpResponse,
        ServeMux,
        createRouter,
        response,
        json,
        html,
        text,
        redirect,
        noContent,
        setCookie,
        httpError,
        badRequest,
        unauthorized,
        forbidden,
        notFound,
        conflict,
        methodNotAllowed,
        recover,
        requestId,
        logger,
        securityHeaders,
        cors,
        compose,
        serve,
        parseCookies,
        formatSetCookie,
    });
}
