function installOtel(ops, internals) {
    "use strict";

    const I = internals;
    const P = I.primordials;
    const objectCreate = P.objectCreate;
    const defineProperty = P.objectDefineProperty;
    const freeze = P.objectFreeze;
    const getOwnDesc = P.objectGetOwnPropertyDescriptor;
    const getOwnNames = P.objectGetOwnPropertyNames;
    const getOwnSymbols = P.objectGetOwnPropertySymbols;
    const objectKeys = P.objectKeys;
    const hasOwn = P.hasOwn;
    const arrayIsArray = P.arrayIsArray;
    const arrayPush = P.arrayPush;
    const jsonParse = P.jsonParse;
    const jsonStringify = P.jsonStringify;
    const numberIsFinite = P.numberIsFinite;
    const numberIsInteger = P.numberIsInteger;
    const numberIsSafeInteger = P.numberIsSafeInteger;
    const mathFloor = P.mathFloor;
    const mathMin = P.mathMin;
    const mathMax = P.mathMax;
    const stringCharCodeAt = P.stringCharCodeAt;
    const stringSlice = P.stringSlice;
    const stringToLowerCase = P.stringToLowerCase;
    const stringIndexOf = P.stringIndexOf;
    const strLowerBound = stringToLowerCase;
    const dateNow = P.dateNow;
    const DateCtor = P.Date;
    const dateParse = P.dateParse;
    const dateToIso = P.dateToIsoString;
    const BigIntCtor = P.BigInt;
    const PromiseCtor = P.Promise;
    const NativeError = P.Error;
    const NativeTypeError = P.TypeError;
    const weakMapGet = P.weakMapGet;
    const weakMapSet = P.weakMapSet;
    const weakMapHas = P.weakMapHas;
    const weakMapDelete = P.weakMapDelete;
    const makeWeakMap = P.WeakMap;
    const makeMap = P.Map;
    const makeSet = P.Set || Set;
    const mapGet = P.mapGet;
    const mapSet = P.mapSet;
    const mapHas = P.mapHas;
    const mapDelete = P.mapDelete;
    const rawSetHas = P.setHas;
    function setContains(set, value) {
        if (rawSetHas) return rawSetHas(set, value) === true;
        return set.has(value) === true;
    }
    const symbolDispose = P.symbolDispose;
    const symbolAsyncDispose = P.symbolAsyncDispose;
    const MAX_SAFE = P.maxSafeInteger;

    function isObject(value) {
        return value !== null && typeof value === "object";
    }
    function isProxy(value) {
        if (!isObject(value)) return false;
        try {
            return ops.isProxy(value) === true;
        } catch {
            return true;
        }
    }
    function ownData(obj, key) {
        if (!isObject(obj)) return undefined;
        let desc;
        try {
            desc = getOwnDesc(obj, key);
        } catch {
            return undefined;
        }
        if (!desc || !hasOwn(desc, "value")) return undefined;
        return desc.value;
    }
    function ownKeys(obj) {
        if (!isObject(obj)) return [];
        const names = getOwnNames(obj);
        const out = [];
        for (let i = 0; i < names.length; i += 1) arrayPush(out, names[i]);
        return out;
    }
    function rejectSymbolKeys(obj) {
        if (!getOwnSymbols) return false;
        let syms;
        try { syms = getOwnSymbols(obj); } catch { return true; }
        return syms && syms.length > 0;
    }

    // ------------------------------------------------------------- JSON encoding
    // Encodes only our own null-prototype records and dense arrays without
    // consulting toJSON, getters, or mutable prototypes.
    function encodeJson(value, depth) {
        if (depth > 16) throw new Error("json depth");
        if (value === null) return "null";
        const kind = typeof value;
        if (kind === "string") return jsonStringify(value);
        if (kind === "boolean") return value ? "true" : "false";
        if (kind === "number") {
            if (!numberIsFinite(value)) throw new Error("non-finite");
            return jsonStringify(value);
        }
        if (kind === "bigint") {
            return "{\"$vaelOtelType\":\"bigint\",\"value\":" + jsonStringify(value.toString()) + "}";
        }
        if (kind === "undefined" || kind === "function" || kind === "symbol") {
            throw new Error("unencodable");
        }
        if (arrayIsArray(value)) {
            let out = "[";
            for (let i = 0; i < value.length; i += 1) {
                if (i > 0) out += ",";
                const item = value[i];
                if (item === undefined || typeof item === "function" || typeof item === "symbol") {
                    out += "null";
                } else {
                    out += encodeJson(item, depth + 1);
                }
            }
            return out + "]";
        }
        const keys = objectKeys(value);
        let out = "{";
        let first = true;
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            const desc = getOwnDesc(value, key);
            if (!desc || !hasOwn(desc, "value")) continue;
            const item = desc.value;
            if (item === undefined || typeof item === "function" || typeof item === "symbol") continue;
            if (!first) out += ",";
            first = false;
            out += jsonStringify(key) + ":" + encodeJson(item, depth + 1);
        }
        return out + "}";
    }
    function jsonString(value) {
        return jsonStringify(value);
    }
    function bytesToBase64(bytes) {
        const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let out = "";
        let i = 0;
        for (; i + 2 < bytes.length; i += 3) {
            const n = ((bytes[i] << 16) | (bytes[i + 1] << 8) | bytes[i + 2]) >>> 0;
            out += alphabet[(n >>> 18) & 63] + alphabet[(n >>> 12) & 63]
                + alphabet[(n >>> 6) & 63] + alphabet[n & 63];
        }
        if (i < bytes.length) {
            const a = bytes[i];
            out += alphabet[(a >>> 2) & 63];
            if (i + 1 < bytes.length) {
                const b = bytes[i + 1];
                out += alphabet[((a & 3) << 4) | ((b >>> 4) & 15)]
                    + alphabet[(b & 15) << 2] + "=";
            } else {
                out += alphabet[(a & 3) << 4] + "==";
            }
        }
        return out;
    }

    // ---------------------------------------------------------------- outcomes
    function parseOutcome(text) {
        let raw;
        try {
            raw = jsonParse(text);
        } catch {
            return { ok: false, code: "VAEL_OTEL_INTERNAL" };
        }
        if (!isObject(raw)) return { ok: false, code: "VAEL_OTEL_INTERNAL" };
        if (ownData(raw, "ok") === true) {
            return { ok: true, value: ownData(raw, "value") };
        }
        return {
            ok: false,
            code: typeof ownData(raw, "code") === "string" ? ownData(raw, "code") : "VAEL_OTEL_INTERNAL",
            message: typeof ownData(raw, "message") === "string" ? ownData(raw, "message") : undefined,
            signal: typeof ownData(raw, "signal") === "string" ? ownData(raw, "signal") : undefined,
            status: typeof ownData(raw, "status") === "number" ? ownData(raw, "status") : undefined,
            rejected: typeof ownData(raw, "rejected") === "number" ? ownData(raw, "rejected") : undefined,
        };
    }
    function callOp(name, ...args) {
        try {
            const fn = ops[name];
            if (typeof fn !== "function") return { ok: false, code: "VAEL_OTEL_INTERNAL" };
            return parseOutcome(fn.apply(undefined, args));
        } catch {
            return { ok: false, code: "VAEL_OTEL_INTERNAL" };
        }
    }

    const OTEL_CODES = new makeSet([
        "VAEL_OTEL_CONFIG", "VAEL_OTEL_POLICY", "VAEL_OTEL_UNAVAILABLE",
        "VAEL_OTEL_ALREADY_CONFIGURED", "VAEL_OTEL_BUSY", "VAEL_OTEL_CLOSED",
        "VAEL_OTEL_OVERFLOW", "VAEL_OTEL_ENCODING", "VAEL_OTEL_TIMEOUT",
        "VAEL_OTEL_NETWORK", "VAEL_OTEL_TLS", "VAEL_OTEL_HTTP",
        "VAEL_OTEL_RESPONSE", "VAEL_OTEL_PARTIAL", "VAEL_OTEL_INTERNAL",
    ]);
    const DEFAULT_MESSAGES = {
        VAEL_OTEL_CONFIG: "invalid OTLP configuration",
        VAEL_OTEL_POLICY: "OTLP policy rejected the configuration",
        VAEL_OTEL_UNAVAILABLE: "OTLP export is unavailable in this host",
        VAEL_OTEL_ALREADY_CONFIGURED: "OTLP is already configured",
        VAEL_OTEL_BUSY: "an OTLP control operation is already in progress",
        VAEL_OTEL_CLOSED: "the OTLP exporter is closed",
        VAEL_OTEL_OVERFLOW: "local OTLP capacity was exceeded",
        VAEL_OTEL_ENCODING: "an OTLP record could not be encoded",
        VAEL_OTEL_TIMEOUT: "the OTLP operation timed out",
        VAEL_OTEL_NETWORK: "OTLP network delivery failed",
        VAEL_OTEL_TLS: "OTLP TLS verification failed",
        VAEL_OTEL_HTTP: "OTLP collector rejected the request",
        VAEL_OTEL_RESPONSE: "OTLP collector acknowledgement was invalid",
        VAEL_OTEL_PARTIAL: "OTLP collector partially rejected the request",
        VAEL_OTEL_INTERNAL: "internal OTLP failure",
    };

    class OtelError extends NativeError {
        constructor(code, message) {
            if (typeof code !== "string" || !setContains(OTEL_CODES, code)) {
                throw new NativeTypeError("OtelError code must be a known VAEL_OTEL_* code");
            }
            const text = typeof message === "string" && message !== ""
                ? message
                : DEFAULT_MESSAGES[code];
            super(text);
            defineProperty(this, "name", {
                value: "OtelError", writable: false, configurable: false, enumerable: false,
            });
            defineProperty(this, "code", {
                value: code, writable: false, configurable: false, enumerable: true,
            });
            weakMapSet(otelErrorMeta, this, {
                signal: undefined, status: undefined, rejected: undefined,
            });
            try { freeze(this); } catch { /* best effort */ }
        }
    }
    const otelErrorMeta = new makeWeakMap();
    function defineErrorMetaAccessor(name) {
        defineProperty(OtelError.prototype, name, {
            enumerable: false,
            configurable: false,
            get() {
                const meta = weakMapGet(otelErrorMeta, this);
                return meta ? meta[name] : undefined;
            },
        });
    }
    defineErrorMetaAccessor("signal");
    defineErrorMetaAccessor("status");
    defineErrorMetaAccessor("rejected");
    freeze(OtelError);
    freeze(OtelError.prototype);

    function makeError(code, message, meta) {
        const err = new OtelError(code, message);
        if (meta) {
            const store = {
                signal: meta.signal,
                status: typeof meta.status === "number" ? meta.status : undefined,
                rejected: typeof meta.rejected === "number" ? meta.rejected : undefined,
            };
            weakMapSet(otelErrorMeta, err, store);
        }
        return err;
    }
    function configError() {
        return makeError("VAEL_OTEL_CONFIG");
    }
    function fromOutcome(outcome) {
        const code = typeof outcome.code === "string" && setContains(OTEL_CODES, outcome.code)
            ? outcome.code
            : "VAEL_OTEL_INTERNAL";
        const message = typeof outcome.message === "string" && outcome.message !== ""
            ? outcome.message
            : undefined;
        return makeError(code, message, outcome);
    }
    function fromOpFailure(outcome) {
        if (outcome.code === "VAEL_TELEMETRY_PROVIDER_LOCKED") return I.lockedError();
        if (outcome.code === "VAEL_TELEMETRY_PROVIDER_VETOED") return I.vetoedError();
        return fromOutcome(outcome);
    }
    function newPromiseOutside(executor) {
        if (I && typeof I.runOutsideContext === "function") {
            return I.runOutsideContext(() => new PromiseCtor(executor));
        }
        return new PromiseCtor(executor);
    }
    function resolvedPromise() {
        return newPromiseOutside((resolve) => resolve());
    }
    function rejectedPromise(error) {
        return newPromiseOutside((_resolve, reject) => reject(error));
    }
    function promiseThen(promise, onOk, onErr) {
        if (!promise || typeof promise.then !== "function") {
            try { onOk(promise); } catch { /* ignore */ }
            return;
        }
        const thenFn = promise.then;
        thenFn.call(promise, onOk, onErr);
    }
    function callOutcome(name, ...args) {
        const out = callOp(name, ...args);
        if (!out.ok) throw fromOpFailure(out);
        return out.value;
    }
    function noteDrop(id, signal, reason, count) {
        if (!id) return;
        callOp("noteDrop", id, signal, reason, count);
    }
    function validateTimeout(timeoutMs) {
        if (timeoutMs === undefined) return 5000;
        if (typeof timeoutMs !== "number" || !numberIsFinite(timeoutMs)
            || !numberIsInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 600000) {
            return -1;
        }
        return timeoutMs;
    }

    // ------------------------------------------------------------ options ingress
    const OPTION_KEYS = new makeSet([
        "disabled", "endpoint", "endpoints", "protocol", "compression", "headers",
        "timeoutMs", "allowLoopback", "allowInsecureLoopback", "serviceName",
        "resourceAttributes", "sampler", "samplerArg", "logLevel",
        "maxQueueSize", "maxBatchSize", "scheduleDelayMs",
        "metricIntervalMs", "metricTimeoutMs",
    ]);
    const BOOL_OPTIONS = new makeSet(["disabled", "allowLoopback", "allowInsecureLoopback"]);
    const INT_OPTIONS = new makeSet([
        "timeoutMs", "maxQueueSize", "maxBatchSize", "scheduleDelayMs",
        "metricIntervalMs", "metricTimeoutMs",
    ]);
    const STRING_OPTIONS = new makeSet([
        "endpoint", "protocol", "compression", "serviceName", "sampler", "logLevel",
    ]);
    const SIGNALS = new makeSet(["logs", "traces", "metrics"]);
    function inArraySeen(seen, value) {
        if (!seen) return false;
        for (let i = 0; i < seen.length; i += 1) if (seen[i] === value) return true;
        return false;
    }
    function rejectProxyTree(value, depth, seen) {
        if (!isObject(value)) return true;
        if (isProxy(value)) return false;
        if (depth > 8) return false;
        if (inArraySeen(seen, value)) return true;
        if (seen) arrayPush(seen, value);
        if (arrayIsArray(value)) {
            for (let i = 0; i < value.length && i < 256; i += 1) {
                const desc = getOwnDesc(value, "" + i);
                if (desc && hasOwn(desc, "value") && !rejectProxyTree(desc.value, depth + 1, seen)) return false;
            }
            return true;
        }
        const keys = ownKeys(value);
        for (let i = 0; i < keys.length && i < 256; i += 1) {
            const desc = getOwnDesc(value, keys[i]);
            if (!desc) continue;
            if (!hasOwn(desc, "value")) return false;
            if (!rejectProxyTree(desc.value, depth + 1, seen)) return false;
        }
        return true;
    }
    function readProtoRecord(obj, valueKind) {
        if (!isObject(obj) || arrayIsArray(obj) || isProxy(obj)) throw configError();
        if (rejectSymbolKeys(obj)) throw configError();
        const names = ownKeys(obj);
        const out = objectCreate(null);
        for (let i = 0; i < names.length; i += 1) {
            const key = names[i];
            if (key === "__proto__" || key === "toJSON") throw configError();
            const entry = ownData(obj, key);
            if (entry === undefined) {
                const desc = getOwnDesc(obj, key);
                if (desc) throw configError();
                continue;
            }
            if (valueKind === "endpoint") {
                if (!setContains(SIGNALS, key)) throw configError();
                if (typeof entry !== "string" || entry === "") throw configError();
                out[key] = entry;
            } else if (valueKind === "headers") {
                if (key === "" || typeof entry !== "string" || entry === "") throw configError();
                out[key] = entry;
            } else {
                if (key === "") throw configError();
                const t = typeof entry;
                if (t === "string") {
                    if (entry === "") throw configError();
                    out[key] = entry;
                } else if (t === "number") {
                    if (!numberIsFinite(entry)) throw configError();
                    out[key] = entry;
                } else if (t === "boolean") {
                    out[key] = entry;
                } else {
                    throw configError();
                }
            }
        }
        return out;
    }
    function sanitizeOptions(options) {
        if (options === undefined) return "{}";
        if (!isObject(options) || arrayIsArray(options) || isProxy(options)) throw configError();
        if (rejectSymbolKeys(options)) throw configError();
        const names = ownKeys(options);
        const clean = objectCreate(null);
        for (let i = 0; i < names.length; i += 1) {
            const key = names[i];
            if (!setContains(OPTION_KEYS, key)) throw configError();
            const desc = getOwnDesc(options, key);
            if (!desc) continue;
            if (!hasOwn(desc, "value")) throw configError();
            const value = desc.value;
            if (value === undefined) continue;
            if (value === null) throw configError();
            if (setContains(BOOL_OPTIONS, key)) {
                if (typeof value !== "boolean") throw configError();
                clean[key] = value;
            } else if (setContains(INT_OPTIONS, key)) {
                if (typeof value !== "number" || !numberIsFinite(value)
                    || !numberIsInteger(value) || value < 0 || !numberIsSafeInteger(value)) {
                    throw configError();
                }
                clean[key] = value;
            } else if (key === "samplerArg") {
                if (typeof value !== "number" || !numberIsFinite(value)) throw configError();
                clean[key] = value;
            } else if (setContains(STRING_OPTIONS, key)) {
                if (typeof value !== "string" || value === "") throw configError();
                clean[key] = value;
            } else if (key === "endpoints") {
                clean[key] = readProtoRecord(value, "endpoint");
            } else if (key === "headers") {
                clean[key] = readProtoRecord(value, "headers");
            } else if (key === "resourceAttributes") {
                clean[key] = readProtoRecord(value, "resource");
            }
        }
        return encodeJson(clean, 0);
    }

    // ------------------------------------------------------------ record ingress
    function isoToMillis(value) {
        if (typeof value !== "string") return null;
        let ms;
        try { ms = dateParse(value); } catch { return null; }
        if (typeof ms !== "number" || !numberIsFinite(ms) || mathFloor(ms) !== ms || ms < 0) return null;
        if (!numberIsSafeInteger(ms)) return null;
        let canonical;
        try { canonical = dateToIso(new DateCtor(ms)); } catch { return null; }
        if (canonical !== value) return null;
        return ms;
    }
    function cleanText(text, maxBytes) {
        return I.cleanText(typeof text === "string" ? text : "", maxBytes);
    }
    function isByteView(value) {
        return P.Uint8Array !== undefined && value instanceof P.Uint8Array;
    }
    function scrubExportValue(value, depth, budget, seen) {
        if (depth > 5) return "[TRUNCATED]";
        if (value === null) return null;
        const kind = typeof value;
        if (kind === "string") return I.redactValue(value);
        if (kind === "boolean") return value;
        if (kind === "number") return value;
        if (kind === "bigint") {
            const tag = objectCreate(null);
            tag.$vaelOtelType = "bigint";
            tag.value = "" + value;
            return tag;
        }
        if (kind === "undefined" || kind === "function" || kind === "symbol") return "[TRUNCATED]";
        if (isByteView(value)) {
            const bytes = [];
            const limit = mathMin(value.length, 64 * 1024);
            for (let i = 0; i < limit; i += 1) arrayPush(bytes, value[i]);
            const tag = objectCreate(null);
            tag.$vaelOtelType = "bytes";
            tag.value = bytesToBase64(bytes);
            return tag;
        }
        if (inArraySeen(seen, value)) return "[TRUNCATED]";
        arrayPush(seen, value);
        try {
            if (arrayIsArray(value)) {
                const out = [];
                const limit = mathMin(value.length, 64);
                for (let i = 0; i < limit; i += 1) {
                    budget.nodes += 1;
                    if (budget.nodes > 1024) { arrayPush(out, "[TRUNCATED]"); break; }
                    const desc = getOwnDesc(value, "" + i);
                    if (!desc || !hasOwn(desc, "value")) {
                        arrayPush(out, null);
                    } else {
                        const item = desc.value;
                        if (item === undefined || typeof item === "function" || typeof item === "symbol") {
                            arrayPush(out, null);
                        } else {
                            arrayPush(out, scrubExportValue(item, depth + 1, budget, seen));
                        }
                    }
                }
                return out;
            }
            const out = objectCreate(null);
            const keys = objectKeys(value);
            let count = 0;
            let truncated = false;
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                if (key === "__proto__" || key === "prototype" || key === "constructor" || key === "toJSON") continue;
                if (key === "__truncated_attrs") continue;
                if (count >= 64) { truncated = true; break; }
                const desc = getOwnDesc(value, key);
                if (!desc || !hasOwn(desc, "value")) continue;
                const item = desc.value;
                if (item === undefined || typeof item === "function" || typeof item === "symbol") continue;
                budget.nodes += 1;
                if (budget.nodes > 1024) { truncated = true; break; }
                const safeKey = key === "__overflow" ? key : cleanText(key, 256);
                if (safeKey === "") continue;
                count += 1;
                if (hasOwn(out, safeKey)) continue;
                out[safeKey] = I.isSensitiveKey(key)
                    ? I.REDACTED
                    : scrubExportValue(item, depth + 1, budget, seen);
            }
            if (truncated) out.__truncated_attrs = true;
            return out;
        } finally {
            for (let i = seen.length - 1; i >= 0; i -= 1) {
                if (seen[i] === value) {
                    for (let j = i; j + 1 < seen.length; j += 1) seen[j] = seen[j + 1];
                    seen.length -= 1;
                    break;
                }
            }
        }
    }
    function scrubFields(source) {
        if (source === undefined || source === null) return objectCreate(null);
        if (!isObject(source) || arrayIsArray(source)) return objectCreate(null);
        if (!rejectProxyTree(source, 0, [])) throw new Error("proxy");
        const budget = { nodes: 0 };
        return scrubExportValue(source, 0, budget, []);
    }
    function isoFor(...names) {
        for (let i = 0; i < names.length; i += 1) {
            // no dynamic lookup helper needed; caller handles
        }
        return null;
    }
    function buildLogRecord(record) {
        if (!isObject(record) || isProxy(record)) return null;
        if (!rejectProxyTree(record, 0, [])) return null;
        const timestampMs = isoToMillis(ownData(record, "timestamp"));
        if (timestampMs === null) return null;
        const levelValue = ownData(record, "level");
        if (typeof levelValue !== "string") return null;
        const level = stringToLowerCase(levelValue);
        const out = objectCreate(null);
        out.timestampMs = timestampMs;
        out.level = level;
        const target = ownData(record, "target");
        const logger = ownData(record, "logger");
        const message = ownData(record, "message");
        if (target !== undefined) out.target = cleanText(target, 16384);
        if (logger !== undefined) out.logger = cleanText(logger, 16384);
        out.message = I.cleanMessage(typeof message === "string" ? message : (message === undefined ? "" : String(message)));
        out.fields = scrubFields(ownData(record, "fields"));
        const traceId = ownData(record, "trace_id");
        const spanId = ownData(record, "span_id");
        if (typeof traceId === "string" && typeof spanId === "string") {
            out.trace_id = traceId;
            out.span_id = spanId;
            const flags = ownData(record, "trace_flags");
            if (typeof flags === "number" && numberIsFinite(flags) && numberIsInteger(flags)
                && flags >= 0 && flags <= 255) {
                out.trace_flags = flags;
            }
        }
        return out;
    }
    function buildSpanRecord(record) {
        if (!isObject(record) || isProxy(record)) return null;
        if (!rejectProxyTree(record, 0, [])) return null;
        const name = ownData(record, "name");
        const traceId = ownData(record, "traceId");
        const spanId = ownData(record, "spanId");
        if (typeof name !== "string" || name === "" || typeof traceId !== "string" || typeof spanId !== "string") {
            return null;
        }
        const startMs = isoToMillis(ownData(record, "startTime"));
        const endMs = isoToMillis(ownData(record, "endTime"));
        if (startMs === null || endMs === null || endMs < startMs) return null;
        const traceFlags = ownData(record, "traceFlags");
        if (typeof traceFlags !== "number" || !numberIsFinite(traceFlags)
            || !numberIsInteger(traceFlags) || traceFlags < 0 || traceFlags > 255) {
            return null;
        }
        const out = objectCreate(null);
        out.name = I.cleanMessage(name);
        const kind = ownData(record, "kind");
        if (typeof kind === "string") out.kind = stringToLowerCase(kind);
        out.traceId = traceId;
        out.spanId = spanId;
        const parent = ownData(record, "parentSpanId");
        if (typeof parent === "string" && parent !== "") out.parentSpanId = parent;
        out.traceFlags = traceFlags;
        const stateValue = ownData(record, "tracestate");
        if (stateValue !== undefined && stateValue !== null) {
            let normalized = null;
            try { normalized = I.normalizeTracestate(stateValue); } catch { normalized = null; }
            if (normalized) out.tracestate = I.serializeTracestate(normalized);
        }
        const status = ownData(record, "status");
        if (isObject(status)) {
            let norm = null;
            try { norm = I.normalizeStatus(status); } catch { norm = null; }
            if (norm && norm.code !== "unset") {
                const s = objectCreate(null);
                s.code = norm.code === "ok" ? "ok" : norm.code === "error" ? "error" : "unset";
                if (s.code === "error" && typeof norm.message === "string" && norm.message !== "") {
                    s.message = I.cleanMessage(norm.message);
                }
                if (s.code !== "unset") out.status = s;
            }
        }
        out.attributes = scrubFields(ownData(record, "attributes"));
        const eventsValue = ownData(record, "events");
        const events = [];
        if (arrayIsArray(eventsValue)) {
            const limit = mathMin(eventsValue.length, 64);
            for (let i = 0; i < limit; i += 1) {
                const ev = eventsValue[i];
                if (!isObject(ev) || isProxy(ev)) return null;
                const evName = ownData(ev, "name");
                const evTime = isoToMillis(ownData(ev, "timestamp"));
                if (typeof evName !== "string" || evTime === null) return null;
                const e = objectCreate(null);
                e.name = I.cleanMessage(evName);
                e.timestampMs = evTime;
                e.attributes = scrubFields(ownData(ev, "attributes"));
                arrayPush(events, e);
            }
        }
        if (events.length > 0) out.events = events;
        out.startMs = startMs;
        out.endMs = endMs;
        return out;
    }

    // ------------------------------------------------------------ exporter state
    const exporterStates = new makeWeakMap();
    const providerStates = new makeWeakMap();
    let configured = null;
    let txnCounter = 0;

    function controlsFromValue(value) {
        const controls = objectCreate(null);
        controls.enabled = ownData(value, "enabled") === true;
        const level = ownData(value, "level");
        controls.logLevel = typeof level === "string" ? level : "info";
        const interval = ownData(value, "metricIntervalMs");
        controls.metricIntervalMs = typeof interval === "number" && numberIsFinite(interval)
            && interval >= 100 && interval <= 3600000 ? mathFloor(interval) : 60000;
        const sampler = ownData(value, "sampler");
        controls.sampler = typeof sampler === "string" ? sampler : "parentbased_always_on";
        const threshold = ownData(value, "samplerThreshold");
        controls.samplerThreshold = typeof threshold === "string" ? threshold : null;
        return controls;
    }
    function defaultSignalStats() {
        const s = objectCreate(null);
        s.queued = 0;
        s.inFlight = 0;
        s.accepted = 0;
        s.sent = 0;
        s.dropped = 0;
        s.failed = 0;
        s.rejected = 0;
        s.retries = 0;
        s.warnings = 0;
        s.sampledOut = 0;
        return s;
    }
    function clampCount(value) {
        if (typeof value !== "number" || !numberIsFinite(value) || value <= 0) return 0;
        if (value > MAX_SAFE) return MAX_SAFE;
        return mathFloor(value);
    }
    function frozenSignal(source) {
        const out = objectCreate(null);
        const fields = ["queued", "inFlight", "accepted", "sent", "dropped", "failed",
            "rejected", "retries", "warnings", "sampledOut"];
        for (let i = 0; i < fields.length; i += 1) {
            out[fields[i]] = clampCount(isObject(source) ? ownData(source, fields[i]) : 0);
        }
        const code = isObject(source) ? ownData(source, "lastErrorCode") : undefined;
        if (typeof code === "string" && setContains(OTEL_CODES, code)) out.lastErrorCode = code;
        return freeze(out);
    }
    function frozenStatsFromValue(value) {
        const out = objectCreate(null);
        const state = isObject(value) ? ownData(value, "state") : undefined;
        out.state = state === "disabled" || state === "running" || state === "closing" || state === "closed"
            ? state : "closed";
        out.logs = frozenSignal(isObject(value) ? ownData(value, "logs") : null);
        out.traces = frozenSignal(isObject(value) ? ownData(value, "traces") : null);
        out.metrics = frozenSignal(isObject(value) ? ownData(value, "metrics") : null);
        return freeze(out);
    }
    function defaultStats(stateName) {
        const out = objectCreate(null);
        out.state = stateName;
        out.logs = frozenSignal(null);
        out.traces = frozenSignal(null);
        out.metrics = frozenSignal(null);
        return freeze(out);
    }
    function statSnapshot(state) {
        if (state.disabled) return defaultStats("disabled");
        const out = callOp("stats", state.id);
        if (!out.ok) {
            return state.cachedStats || defaultStats("closed");
        }
        const snapshot = frozenStatsFromValue(out.value);
        state.cachedStats = snapshot;
        return snapshot;
    }

    function makeExporterState(prepared, options) {
        const state = {
            id: 0,
            enabled: false,
            disabled: true,
            state: "disabled",
            controls: null,
            cachedStats: null,
            reader: null,
            pending: null,
            pendingControls: [],
            shutdownPromise: null,
            shutdownSettled: false,
            disposed: false,
            closingHooked: false,
            onClosing: null,
            onShutdownSettled: null,
            onFullyClosed: null,
            reaperTimer: null,
            reaperEpoch: 0,
            collecting: false,
        };
        return state;
    }

    function scheduleTimer(ms, callback, unref) {
        const out = callOp("schedule", mathMax(1, mathFloor(ms)), callback, unref === true);
        if (!out.ok) {
            throw fromOutcome({
                code: out.code === "VAEL_OTEL_UNAVAILABLE" ? "VAEL_OTEL_UNAVAILABLE" : "VAEL_OTEL_INTERNAL",
            });
        }
        return out.value;
    }
    function cancelTimer(handle) {
        if (handle === undefined || handle === null) return;
        callOp("cancelTimer", handle);
    }

    function describeState() {
        // no-op helper retained for clarity
    }
    function makeReader(state) {
        const reader = {
            timer: null,
            attached: false,
            epoch: 0,
            nextCursor: 0,
            state,
        };
        reader.stopTimer = function stopTimer() {
            if (reader.timer !== null && reader.timer !== undefined) {
                const handle = reader.timer;
                reader.timer = null;
                cancelTimer(handle);
            }
        };
        reader.stop = function stopReader() {
            reader.attached = false;
            reader.epoch += 1;
            reader.stopTimer();
        };
        reader.start = function startReader() {
            if (reader.attached) return;
            if (!state.enabled || state.disabled || state.state !== "running") return;
            reader.attached = true;
            reader.epoch += 1;
            scheduleReaderTick(reader, state.controls.metricIntervalMs);
        };
        reader.reset = function resetReader() {
            reader.stopTimer();
            if (reader.attached && state.enabled && state.state === "running") {
                reader.epoch += 1;
                scheduleReaderTick(reader, state.controls.metricIntervalMs);
            }
        };
        reader.collectNow = function collectNow(ticketId) {
            collectMetricsForTicket(state, ticketId);
        };
        return reader;
    }
    function scheduleReaderTick(reader, delayMs) {
        const epoch = reader.epoch;
        const state = reader.state;
        const handle = scheduleTimer(delayMs, () => {
            if (epoch !== reader.epoch) return;
            reader.timer = null;
            if (!reader.attached || !state.enabled || state.state !== "running") return;
            if (!state.collecting) {
                collectPeriodic(state);
            }
            if (epoch === reader.epoch && reader.attached && state.enabled && state.state === "running") {
                scheduleReaderTick(reader, state.controls.metricIntervalMs);
            }
        }, true);
        reader.timer = handle;
    }

    function sanitizeMetricLabels(labels) {
        const out = objectCreate(null);
        if (!isObject(labels)) return out;
        const keys = objectKeys(labels);
        let count = 0;
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            if (key === "__proto__" || key === "toJSON") continue;
            if (count >= 16) break;
            const raw = ownData(labels, key);
            if (raw === undefined) continue;
            count += 1;
            const safeKey = key === "__overflow" ? "__overflow" : cleanText(key, 64);
            if (safeKey === "") continue;
            if (I.isSensitiveKey(safeKey)) {
                out[safeKey] = I.REDACTED;
            } else {
                const text = raw === null ? "" : (typeof raw === "string" ? raw : (typeof raw === "number" || typeof raw === "boolean" ? "" + raw : ""));
                out[safeKey] = cleanText(text, 256);
            }
        }
        return out;
    }
    function labelsKey(labels) {
        const keys = objectKeys(labels);
        let out = "";
        for (let i = 0; i < keys.length; i += 1) {
            out += keys[i] + "=" + labels[keys[i]] + "\u0000";
        }
        return out;
    }
    function collectMetricsForTicket(state, ticketId) {
        if (state.reader) state.reader.epoch = state.reader.epoch;
        let collected;
        try {
            collected = I.collectOtelMetricPoints(512, state.reader ? state.reader.nextCursor : 0, dateNow());
        } catch {
            noteDrop(state.id, "metrics", "encoding", 1);
            return;
        }
        if (state.reader) state.reader.nextCursor = collected.nextCursor || 0;
        if (collected.truncated) {
            noteDrop(state.id, "metrics", "overflow", 1);
        }
        if (!collected.points || collected.points.length === 0) return;
        const nowMs = dateNow();
        const seen = [];
        const points = [];
        let collisionLoss = 0;
        for (let i = 0; i < collected.points.length; i += 1) {
            const point = collected.points[i];
            const safe = objectCreate(null);
            safe.meter = cleanText(point.meter, 1024);
            safe.name = cleanText(point.name, 1024);
            safe.type = point.type;
            safe.description = cleanText(point.description || "", 1024);
            safe.unit = cleanText(point.unit || "", 1024);
            const labels = sanitizeMetricLabels(point.labels);
            safe.labels = labels;
            if (point.startMs !== undefined) safe.startMs = point.startMs;
            if (point.type === "histogram") {
                safe.count = point.count;
                safe.sum = point.sum;
                if (point.min !== undefined) safe.min = point.min;
                if (point.max !== undefined) safe.max = point.max;
                const buckets = [];
                if (point.buckets) {
                    for (let b = 0; b < point.buckets.length; b += 1) {
                        const bucket = objectCreate(null);
                        bucket.bound = point.buckets[b].bound;
                        bucket.count = point.buckets[b].count;
                        arrayPush(buckets, bucket);
                    }
                }
                safe.buckets = buckets;
            } else {
                safe.value = point.value;
            }
            const key = safe.meter + "\u0000" + safe.name + "\u0000" + safe.type + "\u0000"
                + safe.unit + "\u0000" + safe.description + "\u0000" + labelsKey(labels);
            if (inArraySeen(seen, key)) {
                collisionLoss += 1;
                continue;
            }
            arrayPush(seen, key);
            arrayPush(points, safe);
        }
        if (collisionLoss > 0) noteDrop(state.id, "metrics", "overflow", collisionLoss);
        let offset = 0;
        while (offset < points.length) {
            let count = mathMin(64, points.length - offset);
            let text = "";
            while (true) {
                const chunk = [];
                for (let i = 0; i < count; i += 1) arrayPush(chunk, points[offset + i]);
                const root = objectCreate(null);
                root.timestampMs = nowMs;
                root.points = chunk;
                text = encodeJson(root, 0);
                if (text.length <= 256 * 1024 || count === 1) break;
                count = mathMax(1, mathFloor(count / 2));
            }
            if (text.length > 256 * 1024) {
                noteDrop(state.id, "metrics", "encoding", 1);
                offset += count;
                continue;
            }
            callOp("enqueue", state.id, "metrics", text, ticketId);
            offset += count;
        }
    }
    function collectPeriodic(state) {
        if (state.disabled || !state.enabled || state.state !== "running" || state.collecting) return;
        state.collecting = true;
        let ticketId = null;
        try {
            const out = callOp("begin", state.id, "collect", 30000);
            if (!out.ok) return;
            ticketId = ownData(out.value, "ticket");
            if (typeof ticketId !== "number" || ticketId <= 0) return;
            try {
                collectMetricsForTicket(state, ticketId);
            } finally {
                callOp("seal", ticketId);
            }
        } finally {
            state.collecting = false;
        }
    }
    function exportLogRecord(state, record) {
        if (state.disabled || !state.enabled) return;
        let built;
        try { built = buildLogRecord(record); } catch { built = null; }
        if (!built) {
            noteDrop(state.id, "logs", "encoding", 1);
            return;
        }
        let text;
        try { text = encodeJson(built, 0); } catch {
            noteDrop(state.id, "logs", "encoding", 1);
            return;
        }
        if (text.length > 256 * 1024) {
            noteDrop(state.id, "logs", "encoding", 1);
            return;
        }
        callOp("enqueue", state.id, "logs", text, 0);
    }
    function exportSpanRecord(state, record) {
        if (state.disabled || !state.enabled) return;
        let built;
        try { built = buildSpanRecord(record); } catch { built = null; }
        if (!built) {
            noteDrop(state.id, "traces", "encoding", 1);
            return;
        }
        const flags = built.traceFlags;
        if ((flags & 1) === 0) {
            noteDrop(state.id, "traces", "sampledOut", 1);
            return;
        }
        let text;
        try { text = encodeJson(built, 0); } catch {
            noteDrop(state.id, "traces", "encoding", 1);
            return;
        }
        if (text.length > 256 * 1024) {
            noteDrop(state.id, "traces", "encoding", 1);
            return;
        }
        callOp("enqueue", state.id, "traces", text, 0);
    }

    function prepareExporter(options) {
        if (I.isHostLocked()) throw I.lockedError();
        const optionsJson = sanitizeOptions(options);
        const out = callOp("prepare", optionsJson);
        if (!out.ok) throw fromOpFailure(out);
        return out.value;
    }
    function inspectPrepared(value) {
        return {
            id: typeof ownData(value, "id") === "number" ? ownData(value, "id") : 0,
            enabled: ownData(value, "enabled") === true,
            controls: controlsFromValue(value),
        };
    }
    function activatePrepared(id) {
        const out = callOp("activate", id);
        if (!out.ok) throw fromOpFailure(out);
    }
    function cancelSlot(id) {
        if (id) callOp("cancel", id);
    }
    function createExporterFromPrepared(preparedValue) {
        const prepared = inspectPrepared(preparedValue);
        const state = makeExporterState();
        const instance = objectCreate(OtlpExporter.prototype);
        weakMapSet(exporterStates, instance, state);
        state.controls = prepared.controls;
        if (!prepared.enabled) {
            state.disabled = true;
            state.enabled = false;
            state.state = "disabled";
            state.id = 0;
            state.cachedStats = defaultStats("disabled");
            freeze(instance);
            return instance;
        }
        state.id = prepared.id;
        state.disabled = false;
        state.enabled = true;
        state.state = "running";
        state.reader = makeReader(state);
        state.cachedStats = defaultStats("running");
        try {
            activatePrepared(state.id);
        } catch (error) {
            cancelSlot(state.id);
            state.state = "closed";
            state.enabled = false;
            throw error;
        }
        freeze(instance);
        return instance;
    }

    function exporterStateOf(exporter) {
        if (!isObject(exporter)) return undefined;
        return weakMapGet(exporterStates, exporter);
    }
    function assertExporter(exporter) {
        const state = exporterStateOf(exporter);
        if (!state) throw new NativeTypeError("receiver is not an OtlpExporter");
        return state;
    }

    function hookClosing(state) {
        if (state.closingHooked) return;
        state.closingHooked = true;
        if (state.reader) {
            try { state.reader.stop(); } catch { /* best effort */ }
        }
        if (state.onClosing) {
            try { state.onClosing(); } catch { /* policy/restore failures never block close */ }
        }
    }
    function scheduleReaper(state) {
        if (state.reaperTimer !== null && state.reaperTimer !== undefined) return;
        if (state.disabled) return;
        state.reaperEpoch += 1;
        const epoch = state.reaperEpoch;
        const poll = () => {
            state.reaperTimer = null;
            if (epoch !== state.reaperEpoch) return;
            if (state.state === "closed") {
                if (state.onFullyClosed) {
                    try { state.onFullyClosed(); } catch { /* ignore */ }
                }
                return;
            }
            const out = callOp("stats", state.id);
            if (out.ok) {
                const snapshot = frozenStatsFromValue(out.value);
                state.cachedStats = snapshot;
                if (snapshot.state === "closed") {
                    state.state = "closed";
                    state.enabled = false;
                }
            } else {
                state.state = "closed";
                state.enabled = false;
            }
            if (state.state === "closed") {
                if (state.onFullyClosed) {
                    try { state.onFullyClosed(); } catch { /* ignore */ }
                }
                return;
            }
            const next = scheduleTimer(10, poll, true);
            if (epoch === state.reaperEpoch) state.reaperTimer = next;
        };
        try {
            const handle = scheduleTimer(10, poll, true);
            if (epoch === state.reaperEpoch) state.reaperTimer = handle;
        } catch { /* best effort unrefed reaper */ }
    }
    function clearReaper(state) {
        state.reaperEpoch += 1;
        if (state.reaperTimer !== null && state.reaperTimer !== undefined) {
            const handle = state.reaperTimer;
            state.reaperTimer = null;
            cancelTimer(handle);
        }
    }

    function beginControl(state, kind, timeoutMs) {
        const out = callOp("begin", state.id, kind, timeoutMs);
        if (!out.ok) return { error: fromOpFailure(out) };
        const ticket = ownData(out.value, "ticket");
        if (typeof ticket !== "number") {
            return { error: makeError("VAEL_OTEL_INTERNAL") };
        }
        return { ticket };
    }
    function mapCompletionValue(value) {
        const result = ownData(value, "result");
        if (!isObject(result)) return { ok: false, error: makeError("VAEL_OTEL_INTERNAL") };
        if (ownData(result, "ok") === true) return { ok: true };
        const codeValue = ownData(result, "code");
        const code = typeof codeValue === "string" && setContains(OTEL_CODES, codeValue)
            ? codeValue : "VAEL_OTEL_INTERNAL";
        const message = ownData(result, "message");
        const signal = ownData(result, "signal");
        const status = ownData(result, "status");
        const rejected = ownData(result, "rejected");
        return {
            ok: false,
            error: makeError(code, typeof message === "string" && message !== "" ? message : undefined, {
                signal: typeof signal === "string" ? signal : undefined,
                status: typeof status === "number" ? status : undefined,
                rejected: typeof rejected === "number" ? rejected : undefined,
            }),
        };
    }
    function removeControl(state, control) {
        for (let i = 0; i < state.pendingControls.length; i += 1) {
            if (state.pendingControls[i] === control) state.pendingControls[i] = null;
        }
    }
    function pollControl(state, control, resolve, reject) {
        const ticketId = control.ticketId;
        const kind = control.kind;
        let first = true;
        const finish = (err) => {
            if (control.closed) return;
            control.closed = true;
            removeControl(state, control);
            if (control.timer !== null && control.timer !== undefined) {
                const handle = control.timer;
                control.timer = null;
                cancelTimer(handle);
            }
            if (kind === "shutdown") {
                state.shutdownSettled = true;
                if (state.onShutdownSettled) {
                    try { state.onShutdownSettled(err); } catch { /* ignore */ }
                }
            }
            if (err) reject(err);
            else resolve();
        };
        const tick = () => {
            if (control.closed) return;
            const out = callOp("poll", ticketId);
            if (!out.ok) {
                finish(fromOpFailure(out));
                return;
            }
            const value = out.value;
            const phase = isObject(value) ? ownData(value, "state") : undefined;
            if (phase === "ready") {
                const statsValue = ownData(value, "stats");
                if (isObject(statsValue)) state.cachedStats = frozenStatsFromValue(statsValue);
                const completion = mapCompletionValue(value);
                if (kind === "shutdown") {
                    state.enabled = false;
                    if (completion.ok) {
                        state.state = "closed";
                        if (state.cachedStats) {
                            const copy = objectCreate(null);
                            const keys = objectKeys(state.cachedStats);
                            for (let i = 0; i < keys.length; i += 1) copy[keys[i]] = state.cachedStats[keys[i]];
                            copy.state = "closed";
                            state.cachedStats = freeze(copy);
                        }
                    } else {
                        state.state = "closing";
                        scheduleReaper(state);
                    }
                } else if (kind === "flush") {
                    if (state.reader) state.reader.reset();
                }
                finish(completion.ok ? null : completion.error);
                return;
            }
            if (phase === "consumed") {
                finish(makeError("VAEL_OTEL_INTERNAL"));
                return;
            }
            const remOut = callOp("remaining", ticketId);
            let remaining = 0;
            if (remOut.ok && typeof remOut.value === "number") remaining = remOut.value;
            const delayMs = first ? 1 : mathMax(1, mathMin(10, remaining > 0 ? remaining : 1));
            first = false;
            try {
                control.timer = scheduleTimer(delayMs, tick, true);
            } catch (error) {
                if (kind === "shutdown") {
                    cancelSlot(state.id);
                    scheduleReaper(state);
                }
                finish(error instanceof OtelError ? error : makeError("VAEL_OTEL_UNAVAILABLE"));
            }
        };
        try {
            tick();
        } catch (error) {
            finish(error instanceof OtelError ? error : makeError("VAEL_OTEL_INTERNAL"));
        }
    }
    function startLifecycle(state, kind, timeoutMs, collect) {
        return newPromiseOutside((resolve, reject) => {
            if (state.collecting) {
                reject(makeError("VAEL_OTEL_BUSY"));
                return;
            }
            const begun = beginControl(state, kind, timeoutMs);
            if (begun.error) {
                reject(begun.error);
                return;
            }
            const ticketId = begun.ticket;
            const control = { kind, ticketId, timer: null, reject, closed: false };
            arrayPush(state.pendingControls, control);
            if (kind === "shutdown") {
                if (state.reader) {
                    try { state.reader.stop(); } catch { /* best effort */ }
                }
            } else if (kind === "flush" && state.reader) {
                try { state.reader.stopTimer(); } catch { /* best effort */ }
            }
            state.collecting = true;
            try {
                if (collect && state.reader) {
                    state.reader.collectNow(ticketId);
                }
            } catch {
                noteDrop(state.id, "metrics", "encoding", 1);
            } finally {
                state.collecting = false;
                const sealed = callOp("seal", ticketId);
                if (kind === "shutdown") {
                    state.enabled = false;
                    if (state.state === "running") state.state = "closing";
                    hookClosing(state);
                }
                if (!sealed.ok) {
                    control.closed = true;
                    removeControl(state, control);
                    if (kind === "shutdown") {
                        cancelSlot(state.id);
                        scheduleReaper(state);
                    }
                    reject(fromOpFailure(sealed));
                    return;
                }
            }
            pollControl(state, control, resolve, reject);
        });
    }
    class OtlpExporter {
        constructor(options) {
            const preparedValue = prepareExporter(options);
            const prepared = inspectPrepared(preparedValue);
            const state = makeExporterState();
            weakMapSet(exporterStates, this, state);
            state.controls = prepared.controls;
            if (!prepared.enabled) {
                state.disabled = true;
                state.enabled = false;
                state.state = "disabled";
                state.id = 0;
                state.cachedStats = defaultStats("disabled");
                freeze(this);
                return;
            }
            state.id = prepared.id;
            state.disabled = false;
            state.enabled = true;
            state.state = "running";
            state.reader = makeReader(state);
            state.cachedStats = defaultStats("running");
            try {
                activatePrepared(state.id);
            } catch (error) {
                cancelSlot(state.id);
                state.state = "closed";
                state.enabled = false;
                throw error;
            }
            freeze(this);
        }
        get enabled() {
            const state = assertExporter(this);
            return state.enabled;
        }
        stats() {
            const state = assertExporter(this);
            return statSnapshot(state);
        }
        flush(timeoutMs) {
            const state = assertExporter(this);
            return exporterFlush(state, timeoutMs);
        }
        shutdown(timeoutMs) {
            const state = assertExporter(this);
            return exporterShutdownImpl(state, timeoutMs);
        }
    }
    if (symbolAsyncDispose) {
        defineProperty(OtlpExporter.prototype, symbolAsyncDispose, {
            value: function asyncDisposeOtel() {
                return this.shutdown();
            },
            writable: false,
            configurable: false,
            enumerable: false,
        });
    }
    if (symbolDispose) {
        defineProperty(OtlpExporter.prototype, symbolDispose, {
            value: function disposeOtel() {
                const state = assertExporter(this);
                if (state.disposed) return;
                state.disposed = true;
                state.enabled = false;
                clearReaper(state);
                if (state.reader) {
                    try { state.reader.stop(); } catch { /* best effort */ }
                }
                if (!state.disabled) cancelSlot(state.id);
                const pendingError = makeError("VAEL_OTEL_CLOSED");
                const controls = state.pendingControls;
                for (let i = 0; i < controls.length; i += 1) {
                    const control = controls[i];
                    if (!control || control.closed) continue;
                    control.closed = true;
                    controls[i] = null;
                    if (control.timer !== null && control.timer !== undefined) cancelTimer(control.timer);
                    if (control.kind === "shutdown" && !state.shutdownSettled) {
                        state.shutdownSettled = true;
                        if (state.onShutdownSettled) {
                            try { state.onShutdownSettled(pendingError); } catch { /* ignore */ }
                        }
                    }
                    if (typeof control.reject === "function") control.reject(pendingError);
                }
                if (state.state !== "closed") state.state = "closing";
                hookClosing(state);
                scheduleReaper(state);
            },
            writable: false,
            configurable: false,
            enumerable: false,
        });
    }
    Object.defineProperty(OtlpExporter.prototype, "constructor", {
        value: OtlpExporter, writable: false, configurable: false, enumerable: false,
    });
    freeze(OtlpExporter);
    freeze(OtlpExporter.prototype);

    // ----------------------------------------------------------- provider classes
    function makeProvider(state, exporter) {
        const exporterState = assertExporter(exporter);
        return {
            exporter,
            exporterState,
        };
    }
    function providerStateOf(provider, kind) {
        const pstate = isObject(provider) ? weakMapGet(providerStates, provider) : undefined;
        if (!pstate || pstate.kind !== kind) return undefined;
        return pstate;
    }
    function defineProviderCommon(ctor, proto, kind, name, extraGet) {
        /* handled below per class */
    }

    class OtlpLogProvider {
        constructor(exporter) {
            const info = makeProvider(null, exporter);
            weakMapSet(providerStates, this, {
                kind: "log", exporter: info.exporter, exporterState: info.exporterState,
            });
            freeze(this);
        }
        get name() { return "otlp-log"; }
        get level() {
            const ps = providerStateOf(this, "log");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpLogProvider");
            return ps.exporterState.controls ? ps.exporterState.controls.logLevel : "info";
        }
        emit(record) {
            const ps = providerStateOf(this, "log");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpLogProvider");
            try {
                const level = ownData(record, "level");
                if (typeof level === "string") {
                    const rank = I.levelRank(level, I.LEVEL_RANKS.trace);
                    const configuredRank = I.levelRank(ps.exporterState.controls.logLevel, I.LEVEL_RANKS.trace);
                    if (rank < configuredRank || rank >= I.LEVEL_RANKS.silent) return;
                }
                exportLogRecord(ps.exporterState, record);
            } catch { /* hooks never throw */ }
        }
        flush(timeoutMs) {
            const ps = providerStateOf(this, "log");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpLogProvider");
            return exporterFlush(ps.exporterState, timeoutMs);
        }
        shutdown(timeoutMs) {
            const ps = providerStateOf(this, "log");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpLogProvider");
            return exporterShutdown(ps.exporterState, timeoutMs);
        }
    }
    class OtlpTracerProvider {
        constructor(exporter) {
            const info = makeProvider(null, exporter);
            const state = info.exporterState;
            weakMapSet(providerStates, this, {
                kind: "trace", exporter: info.exporter, exporterState: state,
            });
            if (!state.disabled) {
                const binding = objectCreate(null);
                binding.sampler = state.controls.sampler;
                binding.threshold = state.controls.samplerThreshold;
                defineProperty(binding, "active", {
                    enumerable: true, configurable: false,
                    get() { return state.enabled; },
                });
                I.registerSampler(this, binding);
            }
            freeze(this);
        }
        get name() { return "otlp-trace"; }
        onStart() {}
        onEnd(record) {
            const ps = providerStateOf(this, "trace");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpTracerProvider");
            try {
                const flags = ownData(record, "traceFlags");
                if (typeof flags === "number" && (flags & 1) === 0) {
                    noteDrop(ps.exporterState.id, "traces", "sampledOut", 1);
                    return;
                }
                exportSpanRecord(ps.exporterState, record);
            } catch { /* hooks never throw */ }
        }
        flush(timeoutMs) {
            const ps = providerStateOf(this, "trace");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpTracerProvider");
            return exporterFlush(ps.exporterState, timeoutMs);
        }
        shutdown(timeoutMs) {
            const ps = providerStateOf(this, "trace");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpTracerProvider");
            return exporterShutdown(ps.exporterState, timeoutMs);
        }
    }
    class OtlpMeterProvider {
        constructor(exporter) {
            const info = makeProvider(null, exporter);
            weakMapSet(providerStates, this, {
                kind: "meter", exporter: info.exporter, exporterState: info.exporterState,
            });
            if (!info.exporterState.disabled && info.exporterState.reader) {
                I.registerMeterReader(this, info.exporterState.reader);
            }
            freeze(this);
        }
        get name() { return "otlp-metrics"; }
        snapshot() {
            const ps = providerStateOf(this, "meter");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpMeterProvider");
            return I.snapshotMetrics();
        }
        flush(timeoutMs) {
            const ps = providerStateOf(this, "meter");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpMeterProvider");
            return exporterFlush(ps.exporterState, timeoutMs);
        }
        shutdown(timeoutMs) {
            const ps = providerStateOf(this, "meter");
            if (!ps) throw new NativeTypeError("receiver is not an OtlpMeterProvider");
            return exporterShutdown(ps.exporterState, timeoutMs);
        }
    }
    function exporterFlush(state, timeoutMs) {
        const timeout = validateTimeout(timeoutMs);
        if (timeout < 0) return rejectedPromise(configError());
        if (state.disabled) return resolvedPromise();
        if (state.shutdownPromise || state.disposed || state.state === "closing" || state.state === "closed") {
            return rejectedPromise(makeError("VAEL_OTEL_CLOSED"));
        }
        return startLifecycle(state, "flush", timeout, true);
    }
    function exporterShutdownImpl(state, timeoutMs) {
        if (state.shutdownPromise) return state.shutdownPromise;
        const timeout = validateTimeout(timeoutMs);
        if (timeout < 0) return rejectedPromise(configError());
        if (state.disabled) return resolvedPromise();
        if (state.disposed || state.state === "closed") {
            const promise = newPromiseOutside((resolve, reject) => {
                if (state.state === "closed") {
                    if (state.onFullyClosed) {
                        try { state.onFullyClosed(); } catch { /* ignore */ }
                    }
                    if (state.onShutdownSettled) {
                        try { state.onShutdownSettled(null); } catch { /* ignore */ }
                    }
                    resolve();
                    return;
                }
                clearReaper(state);
                let timer = null;
                const epoch = ++state.reaperEpoch;
                const check = () => {
                    if (epoch !== state.reaperEpoch) return;
                    const out = callOp("stats", state.id);
                    if (out.ok) {
                        const snapshot = frozenStatsFromValue(out.value);
                        state.cachedStats = snapshot;
                        if (snapshot.state === "closed") {
                            state.state = "closed";
                            state.enabled = false;
                        }
                    } else {
                        state.state = "closed";
                        state.enabled = false;
                    }
                    if (state.state === "closed") {
                        if (state.onFullyClosed) {
                            try { state.onFullyClosed(); } catch { /* ignore */ }
                        }
                        if (state.onShutdownSettled) {
                            try { state.onShutdownSettled(null); } catch { /* ignore */ }
                        }
                        resolve();
                        return;
                    }
                    try {
                        timer = scheduleTimer(10, check, true);
                    } catch (error) {
                        reject(error instanceof OtelError ? error : makeError("VAEL_OTEL_UNAVAILABLE"));
                    }
                };
                check();
            });
            state.shutdownPromise = promise;
            return promise;
        }
        const promise = startLifecycle(state, "shutdown", timeout, true);
        state.shutdownPromise = promise;
        return promise;
    }
    function exporterShutdown(state, timeoutMs) {
        return exporterShutdownImpl(state, timeoutMs);
    }
    for (const [cls, kind] of [[OtlpLogProvider, "log"], [OtlpTracerProvider, "trace"]]) {
        // constructor prototype name/methods already defined
    }
    Object.defineProperty(OtlpLogProvider.prototype, "constructor", { value: OtlpLogProvider, writable: false, configurable: false, enumerable: false });
    Object.defineProperty(OtlpTracerProvider.prototype, "constructor", { value: OtlpTracerProvider, writable: false, configurable: false, enumerable: false });
    Object.defineProperty(OtlpMeterProvider.prototype, "constructor", { value: OtlpMeterProvider, writable: false, configurable: false, enumerable: false });
    freeze(OtlpLogProvider); freeze(OtlpLogProvider.prototype);
    freeze(OtlpTracerProvider); freeze(OtlpTracerProvider.prototype);
    freeze(OtlpMeterProvider); freeze(OtlpMeterProvider.prototype);

    // The class constructors above are not frozen instances-constructible after
    // freezing; classes remain callable with new. Freeze public constructors
    // after wiring.

    function createOtlpExporter(options) {
        const preparedValue = prepareExporter(options);
        return createExporterFromPrepared(preparedValue);
    }
    function makeConfiguredBinding(state, kind, reader) {
        const binding = objectCreate(null);
        binding.active = false;
        binding.sampler = state.controls.sampler;
        binding.threshold = state.controls.samplerThreshold;
        binding.level = state.controls.logLevel;
        binding.reader = reader || null;
        binding.setActive = function setActive(value) {
            binding.active = value === true;
        };
        binding.deactivate = function deactivate() {
            binding.active = false;
            if (reader) {
                try { reader.stop(); } catch { /* best effort */ }
            }
        };
        if (kind === "log") {
            binding.emit = function bindingEmit(record) {
                if (binding.active === true) exportLogRecord(state, record);
            };
        } else if (kind === "trace") {
            binding.onStart = function bindingOnStart() {};
            binding.onEnd = function bindingOnEnd(record) {
                if (binding.active === true) exportSpanRecord(state, record);
            };
        } else {
            binding.onRecord = undefined;
            binding.snapshot = function bindingSnapshot() {
                return I.snapshotMetrics();
            };
        }
        binding.flush = function bindingFlush(timeoutMs) {
            return exporterFlush(state, timeoutMs);
        };
        binding.shutdown = function bindingShutdown(timeoutMs) {
            return exporterShutdown(state, timeoutMs);
        };
        return binding;
    }
    function configureOtel(options) {
        if (configured !== null) {
            // still run initial policy checks first
            const txn = I.beginOtelTransaction();
            try { throw makeError("VAEL_OTEL_ALREADY_CONFIGURED"); } finally { I.finishOtelTransaction(txn); }
        }
        const token = I.beginOtelTransaction();
        try {
            const preparedValue = prepareExporter(options);
            const prepared = inspectPrepared(preparedValue);
            if (!prepared.enabled) {
                const instance = createExporterFromPrepared(preparedValue);
                return instance;
            }
            const state = makeExporterState();
            const instance = objectCreate(OtlpExporter.prototype);
            weakMapSet(exporterStates, instance, state);
            state.controls = prepared.controls;
            state.id = prepared.id;
            state.disabled = false;
            state.enabled = true;
            state.state = "running";
            state.reader = makeReader(state);
            state.cachedStats = defaultStats("running");
            let activated = false;
            let readerStarted = false;
            try {
                activatePrepared(state.id);
                activated = true;
                state.reader.start();
                readerStarted = true;
                const bindings = {
                    log: makeConfiguredBinding(state, "log", null),
                    trace: makeConfiguredBinding(state, "trace", null),
                    meter: makeConfiguredBinding(state, "meter", state.reader),
                };
                let record;
                try {
                    record = I.installOtelProviders(token, bindings);
                } catch (error) {
                    bindings.log.deactivate();
                    bindings.trace.deactivate();
                    bindings.meter.deactivate();
                    throw error;
                }
                state.onClosing = function onClosing() {
                    I.restoreOtelProviders(record, bindings);
                };
                state.onShutdownSettled = function onShutdownSettled() {
                    if (configured && configured.exporter === instance) configured = null;
                };
                state.onFullyClosed = function onFullyClosed() {
                    if (configured && configured.exporter === instance) configured = null;
                };
                freeze(instance);
                configured = {
                    exporter: instance,
                    state,
                    record,
                    bindings,
                    token,
                };
                return instance;
            } catch (error) {
                if (readerStarted) {
                    try { state.reader.stop(); } catch { /* best effort */ }
                }
                if (activated) cancelSlot(state.id);
                state.enabled = false;
                state.state = "closed";
                throw error;
            }
        } finally {
            I.finishOtelTransaction(token);
        }
    }
    function moduleFlush(timeoutMs) {
        const timeout = validateTimeout(timeoutMs);
        if (timeout < 0) return rejectedPromise(configError());
        if (!configured) return resolvedPromise();
        return configured.exporter.flush(timeout);
    }
    function moduleShutdown(timeoutMs) {
        const timeout = validateTimeout(timeoutMs);
        if (timeout < 0) return rejectedPromise(configError());
        if (!configured) return resolvedPromise();
        const current = configured.exporter;
        const promise = current.shutdown(timeout);
        promiseThen(promise, () => {
            if (configured && configured.exporter === current) configured = null;
        }, () => {
            if (configured && configured.exporter === current) configured = null;
        });
        return promise;
    }

    const otelModule = freeze({
        __proto__: null,
        OtelError,
        OtlpExporter,
        OtlpLogProvider,
        OtlpMeterProvider,
        OtlpTracerProvider,
        configureOtel,
        createOtlpExporter,
        flush: moduleFlush,
        shutdown: moduleShutdown,
    });
    return otelModule;
}
