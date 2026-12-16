function installVaelTelemetry(host) {
    "use strict";

    // Shared `vael:log`, `vael:trace`, and `vael:metrics` implementation for
    // both engines (V8, QuickJS/Lite, wasm32). One factory evaluation returns
    // all three module objects over a single closure state: one intrinsic
    // async-context carrier, one redactor, and one provider-lock state per
    // signal. Zero engine dependencies and zero I/O of its own; the engine
    // supplies optional host hooks (`print`, `getEnv`, `setPromiseHooks`,
    // `getDiagnosticsChannelModule`, `isStdoutTty`, `hostLocked`).

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const defineProperty = Object.defineProperty;
    const freeze = Object.freeze;
    const create = Object.create;
    const objectKeys = Object.keys;
    function objectAssign(target, ...sources) {
        for (const source of sources) {
            if (source === null || source === undefined) continue;
            for (const key of Object.keys(source)) target[key] = source[key];
        }
        return target;
    }
    const hasOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);
    const arraySplice = Function.prototype.call.bind(Array.prototype.splice);
    const mapGet = Function.prototype.call.bind(Map.prototype.get);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapHas = Function.prototype.call.bind(Map.prototype.has);
    const mapDelete = Function.prototype.call.bind(Map.prototype.delete);
    const mapClear = Function.prototype.call.bind(Map.prototype.clear);
    const setAdd = Function.prototype.call.bind(Set.prototype.add);
    const setHas = Function.prototype.call.bind(Set.prototype.has);
    const setDelete = Function.prototype.call.bind(Set.prototype.delete);
    const weakAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const weakHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const nativeStringify = JSON.stringify;
    const nativeParse = JSON.parse;
    const nativeIsFinite = Number.isFinite;
    const mathFloor = Math.floor;
    const mathMax = Math.max;
    const mathMin = Math.min;
    const dateNow = Date.now;
    const symbolDispose = typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;
    const cryptoObj = typeof globalThis.crypto === "object" && globalThis.crypto !== null
        ? globalThis.crypto
        : null;

    if (!host || typeof host !== "object") {
        throw new NativeTypeError("vael telemetry host must be an object");
    }
    const hostPrint = typeof host.print === "function" ? host.print : null;
    const hostGetEnv = typeof host.getEnv === "function" ? host.getEnv : null;
    const hostLockedInitially = host.hostLocked === true;
    const hostSink = typeof host.hostSink === "function" ? host.hostSink : null;
    const hostEmitTracing = typeof host.emitTracing === "function" ? host.emitTracing : null;
    function emitToHost(level, target, message) {
        try {
            if (hostSink) hostSink(level, target, message);
            else if (hostEmitTracing) hostEmitTracing(level, target, message);
        } catch {
            // Host sinks must never break instrumentation call sites.
        }
    }

    function getEnv(name) {
        if (!hostGetEnv) return undefined;
        try {
            const value = hostGetEnv(name);
            return typeof value === "string" && value !== "" ? value : undefined;
        } catch {
            return undefined;
        }
    }

    function printLine(text, isError) {
        if (hostPrint) {
            hostPrint(text, isError);
            return;
        }
        const line = text.endsWith("\n") ? text.slice(0, -1) : text;
        if (isError) console.error(line);
        else console.log(line);
    }

    // ------------------------------------------------------------------ errors
    class TelemetryError extends NativeError {
        constructor(code, message) {
            const text = typeof message === "string" && message !== ""
                ? message
                : String(code);
            super(text);
            defineProperty(this, "name", {
                value: "TelemetryError", writable: true, configurable: true, enumerable: false,
            });
            defineProperty(this, "code", {
                value: String(code), writable: true, configurable: true, enumerable: false,
            });
            if (!text.includes(this.code)) this.message = `${this.code}: ${text}`;
        }
    }
    TelemetryError.prototype.name = "TelemetryError";

    function typeErr(message) {
        return new NativeTypeError(message);
    }

    // ------------------------------------------------------------ CSPRNG ids
    function randomBytes(count) {
        const buf = new Uint8Array(count);
        if (cryptoObj && typeof cryptoObj.getRandomValues === "function") {
            cryptoObj.getRandomValues(buf);
            return buf;
        }
        throw new TelemetryError(
            "VAEL_TELEMETRY_ENTROPY_UNAVAILABLE",
            "no CSPRNG (crypto.getRandomValues) is available",
        );
    }
    function randomHex(byteCount) {
        const bytes = randomBytes(byteCount);
        let hex = "";
        for (let i = 0; i < bytes.length; i += 1) {
            const b = bytes[i];
            hex += (b < 16 ? "0" : "") + b.toString(16);
        }
        return hex;
    }
    function newTraceId() {
        let id = randomHex(16);
        while (id === "00000000000000000000000000000000") id = randomHex(16);
        return id;
    }
    function newSpanId() {
        let id = randomHex(8);
        while (id === "0000000000000000") id = randomHex(8);
        return id;
    }

    // -------------------------------------------------------- async carrier
    // One intrinsic carrier shared by vael:trace spans and vael:log dynamic
    // bindings. It works on V8, QuickJS/Lite, `--no-node-compat`, and wasm32:
    //  1. a host AsyncLocalStorage class, when the engine provides one;
    //  2. otherwise Deno.core.setPromiseHooks through a multiplexer registry
    //     stored on globalThis[Symbol.for("vael.telemetry.promiseHooks")] so
    //     node:async_hooks can compose instead of clobbering;
    //  3. otherwise a Promise.prototype.then zone patch (QuickJS/wasm32),
    //     which composes with node:async_hooks' own patch when both wrap.
    let currentCtx = undefined;
    const carrierAls = typeof host.AsyncLocalStorage === "function"
        ? (() => {
            try {
                return new host.AsyncLocalStorage();
            } catch {
                return null;
            }
        })()
        : null;

    function carrierGet() {
        return carrierAls ? carrierAls.getStore() : currentCtx;
    }
    function carrierRun(value, fn, thisArg, args) {
        if (carrierAls) return carrierAls.run(value, fn, thisArg, args);
        const prev = currentCtx;
        currentCtx = value;
        try {
            return fn.apply(thisArg, args);
        } finally {
            currentCtx = prev;
        }
    }

    let quickjsInject = false;
    function promiseHookRegistry() {
        const registryKey = Symbol.for("vael.telemetry.promiseHooks");
        const existing = globalThis[registryKey];
        if (existing && typeof existing.register === "function") return existing;
        const subs = [];
        const states = new WeakMap();
        let stackTop = null;
        const registry = {
            __vaelHookInstalled: false,
            __vaelInjecting: false,
            register(capture, restore, isActive) {
                if (typeof capture !== "function" || typeof restore !== "function") return;
                arrayPush(subs, {
                    capture,
                    restore,
                    isActive: typeof isActive === "function" ? isActive : null,
                });
            },
            __init(promise) {
                const m = create(null);
                for (let i = 0; i < subs.length; i += 1) {
                    try {
                        m[i] = subs[i].capture();
                    } catch {
                        m[i] = undefined;
                    }
                }
                try {
                    states.set(promise, m);
                } catch {
                    return;
                }
                // QuickJS native hooks wrap `then` invocation, not reaction
                // jobs, so a fulfillment-only restore reaction registered at
                // creation (before user reactions) re-enters the captured
                // context for await continuations; a guarded microtask then
                // unwinds it behind already-queued user jobs. No rejection
                // handler is attached to the source promise.
                let anyActive = false;
                for (let i = 0; i < subs.length; i += 1) {
                    const sub = subs[i];
                    let active = m[i] !== undefined;
                    if (sub.isActive) {
                        try { active = sub.isActive(m[i]) === true; } catch { active = false; }
                    }
                    if (active) anyActive = true;
                }
                if (anyActive && quickjsInject && !registry.__vaelInjecting
                    && promise && typeof promise.then === "function") {
                    registry.__vaelInjecting = true;
                    try {
                        const derived = promise.then(() => {
                            const prevs = create(null);
                            for (let i = 0; i < subs.length; i += 1) {
                                try { prevs[i] = subs[i].restore(m[i]); } catch { prevs[i] = undefined; }
                            }
                            const reset = () => {
                                for (let i = subs.length - 1; i >= 0; i -= 1) {
                                    try {
                                        const now = subs[i].capture();
                                        const same = now === m[i]
                                            || (now && m[i] && typeof now === "object"
                                                && typeof m[i] === "object" && now.context === m[i].context);
                                        if (same) subs[i].restore(prevs[i]);
                                    } catch { /* best effort unwind */ }
                                }
                            };
                            if (typeof globalThis.queueMicrotask === "function") {
                                globalThis.queueMicrotask(reset);
                            } else {
                                Promise.resolve().then(reset);
                            }
                        });
                        if (derived && typeof derived.catch === "function") derived.catch(() => {});
                    } catch {
                        // Injection is best-effort context propagation.
                    } finally {
                        registry.__vaelInjecting = false;
                    }
                }
            },
            __before(promise) {
                let m = null;
                try {
                    m = states.get(promise);
                } catch {
                    m = null;
                }
                if (!m) {
                    stackTop = { __proto__: null, prevs: null, count: 0, prev: stackTop };
                    return;
                }
                const prevs = create(null);
                for (let i = 0; i < subs.length; i += 1) {
                    try {
                        prevs[i] = subs[i].restore(m[i]);
                    } catch {
                        prevs[i] = undefined;
                    }
                }
                stackTop = { __proto__: null, prevs, count: subs.length, prev: stackTop };
            },
            __after() {
                const node = stackTop;
                if (!node) return;
                stackTop = node.prev;
                const prevs = node.prevs;
                if (!prevs) return;
                for (let i = node.count - 1; i >= 0; i -= 1) {
                    try {
                        subs[i].restore(prevs[i]);
                    } catch {
                        // Isolate a failing hook from the others.
                    }
                }
            },
        };
        defineProperty(globalThis, registryKey, {
            value: registry,
            configurable: false,
            writable: false,
            enumerable: false,
        });
        return registry;
    }

    function drainPendingHooks(registry) {
        try {
            const pending = globalThis[Symbol.for("vael.telemetry.pendingHooks")];
            if (pending && Array.isArray(pending.list)) {
                for (let i = 0; i < pending.list.length; i += 1) {
                    const entry = pending.list[i];
                    if (entry && typeof entry.capture === "function" && typeof entry.restore === "function") {
                        registry.register(entry.capture, entry.restore, entry.isActive);
                    }
                }
                pending.list.length = 0;
            }
        } catch {
            // Pending-hook drain is best-effort.
        }
    }

    function installPromiseHookCarrier() {
        const capture = () => currentCtx;
        const captureIsActive = (state) => state !== undefined;
        const restore = (saved) => {
            const prev = currentCtx;
            currentCtx = saved;
            return prev;
        };
        if (host.nativePromiseHooks === true) {
            quickjsInject = true;
            const registry = promiseHookRegistry();
            registry.register(capture, restore, captureIsActive);
            drainPendingHooks(registry);
            return true;
        }
        if (typeof host.setPromiseHooks !== "function") return false;
        try {
            const registry = promiseHookRegistry();
            registry.register(capture, restore, captureIsActive);
            drainPendingHooks(registry);
            if (!registry.__vaelHookInstalled) {
                registry.__vaelHookInstalled = true;
                host.setPromiseHooks(
                    (promise) => registry.__init(promise),
                    (promise) => registry.__before(promise),
                    (promise) => registry.__after(promise),
                    null,
                );
            }
            try {
                freeze(registry);
            } catch {
                // An engine-bootstrapped registry may already be frozen.
            }
            return true;
        } catch {
            return false;
        }
    }

    function installThenPatchCarrier() {
        const marker = Symbol.for("vael.telemetry.thenPatched");
        const current = Promise.prototype.then;
        if (current && current[marker]) return;
        const origThen = current;
        function patchedThen(onFulfilled, onRejected) {
            const captured = currentCtx;
            const wrap = (cb) => (typeof cb === "function"
                ? function wrappedTelemetryCallback(value) {
                    const prev = currentCtx;
                    currentCtx = captured;
                    try {
                        return cb(value);
                    } finally {
                        currentCtx = prev;
                    }
                }
                : cb);
            return origThen.call(this, wrap(onFulfilled), wrap(onRejected));
        }
        defineProperty(patchedThen, marker, { value: true });
        defineProperty(Promise.prototype, "then", {
            value: patchedThen,
            writable: true,
            configurable: true,
        });
    }

    if (!carrierAls) {
        if (!installPromiseHookCarrier()) installThenPatchCarrier();
    }

    // -------------------------------------------------------------- redaction
    const SENSITIVE_KEYS = new Set([
        "password", "passwd", "secret", "token", "api_key", "apikey",
        "authorization", "proxy-authorization", "cookie", "set-cookie",
        "private_key", "client_secret", "x-api-key", "credential",
        "connection_string", "access_token", "refresh_token", "auth_token",
        "session_token", "bearer", "sig", "signature", "x-amz-signature",
        "x-amz-security-token", "api-key",
    ]);
    const ALLOWED_KEYS = new Set([
        "token_type", "token_endpoint_auth_method", "max_tokens",
        "prompt_tokens", "completion_tokens", "total_tokens",
    ]);
    const MAX_ATTRS = 64;
    const MAX_STRING_BYTES = 16 * 1024;
    const MAX_MESSAGE_BYTES = 64 * 1024;
    const REDACTED = "[REDACTED]";

    function stripControl(text) {
        let out = "";
        for (let i = 0; i < text.length; i += 1) {
            const code = text.charCodeAt(i);
            if (code === 0x1b) {
                let j = i + 1;
                if (text[j] === "[") {
                    j += 1;
                    while (j < text.length) {
                        const c = text.charCodeAt(j);
                        j += 1;
                        if (c >= 0x40 && c <= 0x7e) break;
                    }
                    i = j - 1;
                } else if (j < text.length) {
                    i = j;
                }
                continue;
            }
            if (code < 0x20 || code === 0x7f) {
                out += " ";
                continue;
            }
            if (code >= 0x80 && code <= 0x9f) {
                out += " ";
                continue;
            }
            if (
                code === 0x061c || code === 0x200e || code === 0x200f
                || code === 0x2028 || code === 0x2029 || code === 0xfeff
                || (code >= 0x202a && code <= 0x202e)
                || (code >= 0x2066 && code <= 0x2069)
            ) {
                // Bidi, line/paragraph separator, and invisible controls.
                continue;
            }
            out += text[i];
        }
        return out;
    }

    function utf8ByteLength(text) {
        let bytes = 0;
        for (let i = 0; i < text.length; i += 1) {
            const code = text.charCodeAt(i);
            if (code < 0x80) {
                bytes += 1;
            } else if (code < 0x800) {
                bytes += 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    i += 1;
                } else {
                    bytes += 3;
                }
            } else {
                bytes += 3;
            }
        }
        return bytes;
    }

    function truncateUtf8(text, maxBytes) {
        if (utf8ByteLength(text) <= maxBytes) return text;
        const suffix = "...[truncated]";
        const budget = mathMax(0, maxBytes - 14);
        let used = 0;
        let end = 0;
        while (end < text.length) {
            const code = text.charCodeAt(end);
            let width = 1;
            let bytes = 1;
            if (code >= 0x80 && code < 0x800) {
                bytes = 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = end + 1 < text.length ? text.charCodeAt(end + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    width = 2;
                    bytes = 4;
                } else {
                    bytes = 3;
                }
            } else if (code >= 0x800) {
                bytes = 3;
            }
            if (used + bytes > budget) break;
            used += bytes;
            end += width;
        }
        return text.slice(0, end) + suffix;
    }

    function truncateBytesNoSuffix(text, maxBytes) {
        const truncated = truncateUtf8(text, maxBytes);
        return truncated.endsWith("...[truncated]")
            ? truncated.slice(0, -14)
            : truncated;
    }

    const QUERY_SENSITIVE = new Set([
        "token", "api_key", "apikey", "api-key", "x-api-key", "sig",
        "signature", "secret", "password", "passwd", "auth",
        "access_token", "x-amz-security-token", "x-amz-signature",
        "credential", "key",
    ]);

    function hexValue(code) {
        if (code >= 0x30 && code <= 0x39) return code - 0x30;
        if (code >= 0x61 && code <= 0x66) return code - 0x57;
        if (code >= 0x41 && code <= 0x46) return code - 0x37;
        return -1;
    }

    function percentDecodeName(name) {
        let out = "";
        for (let i = 0; i < name.length; i += 1) {
            if (name[i] === "%" && i + 2 < name.length + 1 && i + 2 <= name.length - 1) {
                const hi = hexValue(name.charCodeAt(i + 1));
                const lo = hexValue(name.charCodeAt(i + 2));
                if (hi >= 0 && lo >= 0) {
                    out += String.fromCharCode(hi * 16 + lo);
                    i += 2;
                    continue;
                }
            }
            out += name[i];
        }
        return out.toLowerCase();
    }

    function isSchemeChar(code) {
        return (code >= 0x30 && code <= 0x39) || (code >= 0x41 && code <= 0x5a)
            || (code >= 0x61 && code <= 0x7a) || code === 0x2b || code === 0x2d
            || code === 0x2e;
    }

    // Linear-time O(n) URL scrubbing via indexOf scans; no backtracking regex.
    function scrubUrlText(text) {
        // Pass 1: redact userinfo (user:pass@ and user@) in scheme://authority.
        let first = "";
        let start = 0;
        while (true) {
            const idx = text.indexOf("://", start);
            if (idx < 0) {
                first += text.slice(start);
                break;
            }
            let schemeStart = idx;
            while (schemeStart > start && isSchemeChar(text.charCodeAt(schemeStart - 1))) {
                schemeStart -= 1;
            }
            const schemeCode = schemeStart < idx ? text.charCodeAt(schemeStart) : 0;
            const schemeOk = schemeStart < idx && idx - schemeStart <= 32
                && ((schemeCode >= 0x41 && schemeCode <= 0x5a)
                    || (schemeCode >= 0x61 && schemeCode <= 0x7a));
            if (!schemeOk) {
                first += text.slice(start, idx + 3);
                start = idx + 3;
                continue;
            }
            const authStart = idx + 3;
            let authEnd = authStart;
            while (authEnd < text.length) {
                const c = text[authEnd];
                if (c === "/" || c === "?" || c === "#" || c <= " " || c === '"'
                    || c === "'" || c === "<" || c === ">") break;
                authEnd += 1;
            }
            let at = -1;
            let scan = authStart;
            while (true) {
                const found = text.indexOf("@", scan);
                if (found < 0 || found >= authEnd) break;
                at = found;
                scan = found + 1;
            }
            if (at > authStart) {
                first += text.slice(start, authStart) + REDACTED + "@";
                start = at + 1;
            } else {
                first += text.slice(start, authEnd);
                start = authEnd;
            }
        }
        // Pass 2: redact sensitive query parameter values (percent-decoded names).
        // Chunked slices keep this linear on engines without rope strings.
        const parts = [];
        let chunkStart = 0;
        let i = 0;
        while (i < first.length) {
            const c = first[i];
            if (c === "?" || c === "&") {
                let j = i + 1;
                while (j < first.length) {
                    const nc = first[j];
                    if (nc === "=" || nc === "&" || nc === "#" || nc === '"'
                        || nc === "'" || nc === "<" || nc === ">" || nc <= " ") break;
                    j += 1;
                }
                if (j < first.length && first[j] === "=") {
                    const name = first.slice(i + 1, j);
                    if (name !== "" && QUERY_SENSITIVE.has(percentDecodeName(name))) {
                        let v = j + 1;
                        while (v < first.length) {
                            const vc = first[v];
                            if (vc === "&" || vc === "#" || vc === '"'
                                || vc === "'" || vc === "<" || vc === ">" || vc <= " ") break;
                            v += 1;
                        }
                        arrayPush(parts, first.slice(chunkStart, i + 1 + name.length) + "=" + REDACTED);
                        chunkStart = v;
                        i = v;
                        continue;
                    }
                }
            }
            i += 1;
        }
        arrayPush(parts, first.slice(chunkStart));
        return parts.join("");
    }

    const secretRedactorBrand = new WeakSet();
    class SecretRedactor {
        constructor(secrets) {
            this._secrets = [];
            weakAdd(secretRedactorBrand, this);
            if (secrets !== undefined) {
                const list = Array.isArray(secrets) ? secrets : [secrets];
                for (const secret of list) this.register(secret);
            }
        }

        register(secret) {
            if (!weakHas(secretRedactorBrand, this)) {
                throw typeErr("SecretRedactor method requires a SecretRedactor receiver");
            }
            if (typeof secret !== "string" || secret === "") return this;
            if (!this._secrets.includes(secret)) {
                arrayPush(this._secrets, secret);
                this._secrets.sort((a, b) => b.length - a.length);
            }
            return this;
        }

        add(secret) {
            return this.register(secret);
        }

        redact(text) {
            if (!weakHas(secretRedactorBrand, this)) {
                throw typeErr("SecretRedactor method requires a SecretRedactor receiver");
            }
            if (typeof text !== "string") return text;
            let out = text;
            for (const secret of this._secrets) {
                if (out.includes(secret)) out = out.split(secret).join(REDACTED);
            }
            return out;
        }

        scrubValue(value, depth) {
            if (!weakHas(secretRedactorBrand, this)) {
                throw typeErr("SecretRedactor method requires a SecretRedactor receiver");
            }
            return redactValue(value, depth || 0, this);
        }
    }
    SecretRedactor.prototype.toString = function secretRedactorToString() {
        return "SecretRedactor([redacted])";
    };
    freeze(SecretRedactor);
    freeze(SecretRedactor.prototype);
    freeze(TelemetryError);
    freeze(TelemetryError.prototype);

    const defaultRedactor = new SecretRedactor();

    function isSensitiveKey(key) {
        const lower = String(key).toLowerCase();
        if (ALLOWED_KEYS.has(lower)) return false;
        return SENSITIVE_KEYS.has(lower);
    }

    const getOwnDesc = Object.getOwnPropertyDescriptor;
    function ownDataValue(obj, key) {
        let desc = null;
        try {
            desc = getOwnDesc(obj, key);
        } catch {
            return { omit: true, value: undefined };
        }
        if (!desc || !("value" in desc)) return { omit: true, value: undefined };
        return { omit: false, value: desc.value };
    }
    function copyOwnData(target, source) {
        if (!source || typeof source !== "object") return target;
        for (const key of objectKeys(source)) {
            if (key === "__proto__" || key === "prototype" || key === "constructor") continue;
            const entry = ownDataValue(source, key);
            if (!entry.omit) target[key] = entry.value;
        }
        return target;
    }

    function redactValue(value, depth, redactor) {
        if (typeof value === "string") {
            let out = truncateUtf8(value, MAX_STRING_BYTES);
            if (redactor) out = redactor.redact(out);
            out = scrubUrlText(out);
            return truncateUtf8(out, MAX_STRING_BYTES);
        }
        if (value === null || typeof value !== "object") return value;
        if (depth >= 5) return "[TRUNCATED]";
        if (Array.isArray(value)) {
            const out = [];
            const limit = mathMin(value.length, 64);
            for (let i = 0; i < limit; i += 1) {
                const entry = ownDataValue(value, i);
                arrayPush(out, entry.omit ? "[TRUNCATED]" : redactValue(entry.value, depth + 1, redactor));
            }
            return out;
        }
        const out = create(null);
        const keys = objectKeys(value);
        let count = 0;
        for (const key of keys) {
            if (key === "__proto__" || key === "prototype" || key === "constructor") continue;
            if (key === "toJSON") continue;
            if (count >= MAX_ATTRS) break;
            const entry = ownDataValue(value, key);
            if (entry.omit) continue;
            count += 1;
            const safeKey = truncateBytesNoSuffix(key, 256);
            out[safeKey] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(entry.value, depth + 1, redactor);
        }
        return out;
    }

    function boundedFields(source, redactor) {
        const out = create(null);
        if (!source || typeof source !== "object") return out;
        const keys = objectKeys(source);
        const usedKeys = [];
        let truncated = false;
        for (const key of keys) {
            if (key === "__proto__" || key === "prototype" || key === "constructor") continue;
            if (usedKeys.length >= MAX_ATTRS) {
                truncated = true;
                break;
            }
            const entry = ownDataValue(source, key);
            if (entry.omit) continue;
            const safeKey = truncateBytesNoSuffix(key, 256);
            out[safeKey] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(entry.value, 0, redactor || defaultRedactor);
            arrayPush(usedKeys, safeKey);
        }
        if (truncated) {
            if (usedKeys.length >= MAX_ATTRS && usedKeys.length > 0) {
                delete out[usedKeys[usedKeys.length - 1]];
            }
            out.__truncated_attrs = true;
        }
        return out;
    }

    function cleanMessage(message, redactor) {
        let out = truncateUtf8(typeof message === "string" ? message : String(message), MAX_MESSAGE_BYTES);
        if (redactor) out = redactor.redact(out);
        out = scrubUrlText(out);
        return truncateUtf8(out, MAX_MESSAGE_BYTES);
    }

    // ------------------------------------------------------------------ levels
    const LogLevel = freeze({
        TRACE: "trace",
        DEBUG: "debug",
        INFO: "info",
        WARN: "warn",
        ERROR: "error",
        SILENT: "silent",
    });
    const LEVEL_RANKS = {
        trace: 10, debug: 20, info: 30, warn: 40, error: 50, silent: 60,
    };
    function levelRank(level, fallback) {
        if (level === undefined || level === null) return fallback;
        if (typeof level === "number" && nativeIsFinite(level)) return level;
        if (typeof level === "string") {
            const rank = LEVEL_RANKS[level.toLowerCase()];
            if (rank !== undefined) return rank;
        }
        return fallback;
    }
    function levelName(rank) {
        if (rank >= 60) return "silent";
        if (rank <= 10) return "trace";
        if (rank <= 20) return "debug";
        if (rank <= 30) return "info";
        if (rank <= 40) return "warn";
        return "error";
    }
    function parseEnvLevel() {
        const raw = getEnv("VAEL_LOG") || getEnv("RUST_LOG");
        const fallback = LEVEL_RANKS.info;
        if (!raw) return fallback;
        const parts = raw.split(",");
        for (const part of parts) {
            const token = part.trim();
            if (token && !token.includes("=")) {
                const rank = LEVEL_RANKS[token.toLowerCase()];
                if (rank !== undefined) return rank;
            }
        }
        return fallback;
    }

    // ------------------------------------------------------------ provider core
    // Dispatch functions and policy state live only in closure-private slots
    // captured at registration time. Guest code never receives a mutable
    // handle to them: when locked, getters return a frozen facade whose
    // methods delegate to the captured dispatch but cannot be replaced.
    function makeProviderState(defaultFactory, kind) {
        return {
            provider: null,
            dispatch: null,
            locked: hostLockedInitially,
            veto: null,
            defaultFactory,
            kind,
            busy: false,
            facade: null,
        };
    }
    function captureDispatch(kind, provider) {
        if (kind === "log") {
            const emitFn = provider.emit;
            const flushFn = typeof provider.flush === "function" ? provider.flush : null;
            const shutdownFn = typeof provider.shutdown === "function" ? provider.shutdown : null;
            return freeze({
                __proto__: null,
                provider,
                name: typeof provider.name === "string" ? provider.name : "log-provider",
                level: provider.level,
                emit: (record) => emitFn.call(provider, record),
                flush: flushFn ? () => flushFn.call(provider) : undefined,
                shutdown: shutdownFn ? () => shutdownFn.call(provider) : undefined,
            });
        }
        if (kind === "trace") {
            const onStartFn = typeof provider.onStart === "function" ? provider.onStart : null;
            const onEndFn = typeof provider.onEnd === "function" ? provider.onEnd : null;
            const flushFn = typeof provider.flush === "function" ? provider.flush : null;
            const shutdownFn = typeof provider.shutdown === "function" ? provider.shutdown : null;
            return freeze({
                __proto__: null,
                provider,
                name: typeof provider.name === "string" ? provider.name : "tracer-provider",
                onStart: onStartFn ? (r) => onStartFn.call(provider, r) : undefined,
                onEnd: onEndFn ? (r) => onEndFn.call(provider, r) : undefined,
                flush: flushFn ? () => flushFn.call(provider) : undefined,
                shutdown: shutdownFn ? () => shutdownFn.call(provider) : undefined,
            });
        }
        const onRecordFn = typeof provider.onRecord === "function" ? provider.onRecord : null;
        const snapshotFn = typeof provider.snapshot === "function" ? provider.snapshot : null;
        const flushFn = typeof provider.flush === "function" ? provider.flush : null;
        const shutdownFn = typeof provider.shutdown === "function" ? provider.shutdown : null;
        return freeze({
            __proto__: null,
            provider,
            name: typeof provider.name === "string" ? provider.name : "meter-provider",
            onRecord: onRecordFn ? (sample) => onRecordFn.call(provider, sample) : undefined,
            snapshot: snapshotFn ? () => snapshotFn.call(provider) : undefined,
            flush: flushFn ? () => flushFn.call(provider) : undefined,
            shutdown: shutdownFn ? () => shutdownFn.call(provider) : undefined,
        });
    }
    function currentProvider(state) {
        if (!state.dispatch) {
            const provider = state.defaultFactory();
            state.provider = provider;
            state.dispatch = captureDispatch(state.kind, provider);
            if (state.locked) {
                try { freeze(provider); } catch { /* best effort */ }
            }
        }
        return state.provider;
    }
    function currentDispatch(state) {
        currentProvider(state);
        return state.dispatch;
    }
    function publicProvider(state) {
        const provider = currentProvider(state);
        if (!state.locked) return provider;
        if (state.facade) return state.facade;
        const d = state.dispatch;
        const facade = create(null);
        facade.name = d.name;
        if (state.kind === "log") {
            facade.level = d.level;
            facade.emit = (record) => d.emit(record);
            facade.flush = d.flush;
            facade.shutdown = d.shutdown;
        } else if (state.kind === "trace") {
            facade.onStart = d.onStart;
            facade.onEnd = d.onEnd;
            facade.flush = d.flush;
            facade.shutdown = d.shutdown;
        } else {
            facade.onRecord = d.onRecord;
            facade.snapshot = d.snapshot;
            facade.flush = d.flush;
            facade.shutdown = d.shutdown;
        }
        state.facade = freeze(facade);
        return state.facade;
    }
    function lockedError() {
        return new TelemetryError(
            "VAEL_TELEMETRY_PROVIDER_LOCKED",
            "telemetry provider is locked",
        );
    }
    function vetoedError() {
        return new TelemetryError(
            "VAEL_TELEMETRY_PROVIDER_VETOED",
            "telemetry provider change vetoed",
        );
    }
    function setProvider(state, provider, opts, validate) {
        if (state.locked) throw lockedError();
        if (state.busy) throw vetoedError();
        const options = opts && typeof opts === "object" ? opts : {};
        state.busy = true;
        try {
            const veto = state.veto;
            const current = currentProvider(state);
            if (veto && veto(provider, current) === false) throw vetoedError();
            validate(provider);
            const dispatch = captureDispatch(state.kind, provider);
            state.provider = provider;
            state.dispatch = dispatch;
            state.facade = null;
            if (typeof options.veto === "function") state.veto = options.veto;
            if (options.lock === true) {
                state.locked = true;
                try { freeze(provider); } catch { /* best effort */ }
            }
        } finally {
            state.busy = false;
        }
        return provider;
    }
    function resetProvider(state) {
        if (state.locked) throw lockedError();
        if (state.busy) throw vetoedError();
        state.busy = true;
        try {
            const next = state.defaultFactory();
            const current = currentProvider(state);
            const veto = state.veto;
            if (veto && veto(next, current) === false) throw vetoedError();
            const dispatch = captureDispatch(state.kind, next);
            state.provider = next;
            state.dispatch = dispatch;
            state.veto = null;
            state.facade = null;
            return next;
        } finally {
            state.busy = false;
        }
    }

    // ---------------------------------------------------------------- vael:log
    const logProviderBrand = new WeakSet();
    const loggerBrand = new WeakSet();
    const logState = makeProviderState(() => new ConsoleProvider(), "log");

    function brandLogProvider(provider) {
        weakAdd(logProviderBrand, provider);
        return provider;
    }
    function validateLogProvider(provider) {
        if (!provider || typeof provider !== "object" || typeof provider.emit !== "function") {
            throw typeErr("log provider must be an object with an emit(record) function");
        }
        brandLogProvider(provider);
        return provider;
    }
    function defineLogProvider(spec) {
        if (!spec || typeof spec !== "object" || typeof spec.emit !== "function") {
            throw typeErr("defineLogProvider requires { emit(record) }");
        }
        const provider = {
            name: typeof spec.name === "string" ? spec.name : "custom-log-provider",
            level: spec.level,
            emit: (record) => spec.emit(record),
            flush: typeof spec.flush === "function" ? () => spec.flush() : undefined,
            shutdown: typeof spec.shutdown === "function" ? () => spec.shutdown() : undefined,
        };
        return brandLogProvider(provider);
    }

    function formatPretty(record) {
        const badge = record.level.toUpperCase().padEnd(5, " ");
        let correlation = "";
        if (record.trace_id && record.span_id) {
            correlation = ` [${record.trace_id.slice(0, 8)}..${record.span_id.slice(0, 8)}]`;
        }
        let line = `${record.timestamp} ${badge}${correlation} ${stripControl(record.message)}`;
        const fields = record.fields || {};
        for (const key of objectKeys(fields)) {
            const value = fields[key];
            const rendered = typeof value === "string"
                ? stripControl(value)
                : stripControl(typeof value === "object" && value !== null
                    ? (nativeStringify(value) || String(value))
                    : String(value));
            line += ` ${stripControl(key)}=${rendered}`;
        }
        return `${line}\n`;
    }

    function formatNdjson(record) {
        const out = {
            timestamp: record.timestamp,
            level: record.level,
            target: record.target,
            logger: record.target,
            message: record.message,
        };
        if (record.trace_id !== undefined) out.trace_id = record.trace_id;
        if (record.span_id !== undefined) out.span_id = record.span_id;
        if (record.trace_flags !== undefined) out.trace_flags = record.trace_flags;
        out.fields = record.fields || {};
        return `${nativeStringify(out)}\n`;
    }

    function resolveConsoleFormat(requested) {
        const fromEnv = getEnv("VAEL_LOG_FORMAT");
        const format = requested && requested !== "auto" ? requested : fromEnv || "auto";
        if (format === "json" || format === "ndjson") return "json";
        if (format === "pretty") return "pretty";
        const isTty = typeof host.isStdoutTty === "function" && host.isStdoutTty();
        const noColor = getEnv("NO_COLOR") !== undefined || getEnv("CLICOLOR") === "0";
        return isTty && !noColor ? "pretty" : "json";
    }

    class ConsoleProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "console";
            this.level = options.level !== undefined
                ? options.level
                : levelName(parseEnvLevel());
            this._format = resolveConsoleFormat(
                typeof options.format === "string" ? options.format : undefined,
            );
            this._destination = options.destination !== undefined
                ? options.destination
                : "stderr";
            this._redactor = options.redactor instanceof SecretRedactor
                ? options.redactor
                : null;
            if (options.redactor && typeof options.redactor.redact === "function"
                && !(options.redactor instanceof SecretRedactor)) {
                this._redactor = options.redactor;
            }
            if (Array.isArray(options.secrets)) {
                if (!this._redactor) this._redactor = new SecretRedactor();
                for (const secret of options.secrets) this._redactor.register(secret);
            }
            brandLogProvider(this);
        }

        emit(record) {
            if (!weakHas(logProviderBrand, this)) {
                throw typeErr("ConsoleProvider.emit requires a ConsoleProvider receiver");
            }
            let rec = record;
            if (this._redactor) {
                rec = objectAssign({}, record, {
                    message: this._redactor.redact(record.message),
                    fields: redactValue(record.fields || {}, 0, this._redactor),
                });
            }
            const line = this._format === "json" ? formatNdjson(rec) : formatPretty(rec);
            const dest = this._destination;
            if (typeof dest === "function") {
                dest(line);
                return;
            }
            if (dest && typeof dest === "object" && typeof dest.write === "function") {
                dest.write(line);
                return;
            }
            if (dest === "split") {
                printLine(line, rec.level === "warn" || rec.level === "error");
                return;
            }
            printLine(line, dest !== "stdout");
        }

        flush() {}
        shutdown() {}
    }
    freeze(ConsoleProvider);
    freeze(ConsoleProvider.prototype);

    const MAX_MEMORY_ENTRIES = 10000;
    const MAX_MEMORY_BYTES = 16 * 1024 * 1024;
    function estimateRecordBytes(record) {
        try {
            const text = nativeStringify(record);
            return text ? utf8ByteLength(text) : 64;
        } catch {
            return 1024;
        }
    }
    function pushBounded(backing, record) {
        backing.bytes += estimateRecordBytes(record);
        arrayPush(backing.items, record);
        while (backing.items.length > MAX_MEMORY_ENTRIES
            || backing.bytes > MAX_MEMORY_BYTES) {
            const removed = backing.items.shift();
            backing.bytes -= estimateRecordBytes(removed);
            if (backing.bytes < 0) backing.bytes = 0;
            if (backing.items.length === 0) break;
        }
    }
    const memoryLogBacking = new WeakMap();
    class MemoryProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "memory";
            this.level = options.level !== undefined ? options.level : "trace";
            this._redactor = options.redactor && typeof options.redactor.redact === "function"
                ? options.redactor
                : null;
            if (Array.isArray(options.secrets)) {
                if (!this._redactor) this._redactor = new SecretRedactor();
                for (const secret of options.secrets) this._redactor.register(secret);
            }
            weakMapSet(memoryLogBacking, this, { items: [], bytes: 0 });
            brandLogProvider(this);
        }

        get records() {
            const backing = weakMapGet(memoryLogBacking, this);
            return backing ? arraySlice(backing.items) : [];
        }

        emit(record) {
            if (!weakHas(logProviderBrand, this)) {
                throw typeErr("MemoryProvider.emit requires a MemoryProvider receiver");
            }
            const backing = weakMapGet(memoryLogBacking, this);
            if (!backing) return;
            let rec = record;
            if (this._redactor) {
                rec = objectAssign({}, record, {
                    message: cleanMessage(record.message, this._redactor),
                    fields: redactValue(record.fields || {}, 0, this._redactor),
                });
            }
            pushBounded(backing, rec);
        }

        clear() {
            if (!weakHas(logProviderBrand, this)) {
                throw typeErr("MemoryProvider.clear requires a MemoryProvider receiver");
            }
            const backing = weakMapGet(memoryLogBacking, this);
            if (backing) {
                backing.items.length = 0;
                backing.bytes = 0;
            }
        }

        flush() {}
        shutdown() {}
    }
    freeze(MemoryProvider);
    freeze(MemoryProvider.prototype);

    class NoopProvider {
        constructor() {
            this.name = "noop";
            this.level = "silent";
            brandLogProvider(this);
        }

        emit() {}
        flush() {}
        shutdown() {}
    }
    freeze(NoopProvider);
    freeze(NoopProvider.prototype);

    function providerLevelRank(provider) {
        if (!provider) return LEVEL_RANKS.trace;
        return levelRank(provider.level, LEVEL_RANKS.trace);
    }

    class Logger {
        constructor(name, bindings, provider, level, redactor) {
            this._name = cleanMessage(typeof name === "string" && name !== "" ? name : "vael", defaultRedactor);
            this._bindings = bindings || create(null);
            this._provider = provider || null;
            this._dispatch = provider ? captureDispatch("log", provider) : null;
            this._level = level;
            this._redactor = redactor && typeof redactor.redact === "function" ? redactor : null;
            weakAdd(loggerBrand, this);
        }

        get name() {
            return this._name;
        }

        _effectiveDispatch() {
            return this._dispatch || currentDispatch(logState);
        }

        _enabledRank(rank) {
            const own = levelRank(this._level, LEVEL_RANKS.trace);
            const provided = levelRank(this._effectiveDispatch().level, LEVEL_RANKS.trace);
            return rank >= own && rank >= provided;
        }

        isLevelEnabled(level) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            const rank = levelRank(level, NaN);
            if (rank !== rank) throw typeErr(`unknown log level: ${String(level)}`);
            return this._enabledRank(rank);
        }

        child(bindings) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            const merged = create(null);
            copyOwnData(merged, this._bindings);
            if (bindings && typeof bindings === "object") copyOwnData(merged, bindings);
            return new Logger(this._name, merged, this._provider, this._level, this._redactor);
        }

        _emit(rank, msgOrThunk, fieldsArg) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            if (!this._enabledRank(rank)) return;
            let message = msgOrThunk;
            let callFields = fieldsArg;
            if (typeof msgOrThunk === "function") {
                const produced = msgOrThunk();
                if (Array.isArray(produced)) {
                    message = produced[0];
                    if (callFields === undefined) callFields = produced[1];
                } else {
                    message = produced;
                }
            }
            const merged = create(null);
            for (const key of objectKeys(this._bindings)) {
                const entry = ownDataValue(this._bindings, key);
                if (entry.omit) continue;
                const binding = entry.value;
                const value = typeof binding === "function" ? binding() : binding;
                if (value !== undefined) merged[key] = value;
            }
            if (callFields && typeof callFields === "object") copyOwnData(merged, callFields);
            const redactor = this._redactor || defaultRedactor;
            const store = carrierGet();
            const record = {
                timestamp: new Date(dateNow()).toISOString(),
                level: levelName(rank),
                target: this._name,
                logger: this._name,
                message: cleanMessage(message === undefined ? "" : message, redactor),
                fields: boundedFields(merged, redactor),
            };
            const spanCtx = store && store.__vaelTelemetrySpan === true ? store.context : null;
            if (spanCtx) {
                record.trace_id = spanCtx.traceId;
                record.span_id = spanCtx.spanId;
                record.trace_flags = spanCtx.traceFlags;
            }
            const dispatch = this._effectiveDispatch();
            const enabledNow = levelRank(this._level, LEVEL_RANKS.trace) <= rank
                && levelRank(dispatch.level, LEVEL_RANKS.trace) <= rank;
            if (!enabledNow) return;
            try {
                dispatch.emit(record);
            } finally {
                if (!this._dispatch) emitToHost(record.level, record.target, record.message);
            }
        }

        trace(message, fields) { this._emit(LEVEL_RANKS.trace, message, fields); }
        debug(message, fields) { this._emit(LEVEL_RANKS.debug, message, fields); }
        info(message, fields) { this._emit(LEVEL_RANKS.info, message, fields); }
        warn(message, fields) { this._emit(LEVEL_RANKS.warn, message, fields); }
        error(message, fields) { this._emit(LEVEL_RANKS.error, message, fields); }
    }
    freeze(Logger);
    freeze(Logger.prototype);

    function createLogger(opts) {
        const options = opts && typeof opts === "object" ? opts : {};
        let provider = null;
        if (options.provider !== undefined && options.provider !== null) {
            provider = validateLogProvider(options.provider);
        }
        const bindings = create(null);
        if (options.bindings && typeof options.bindings === "object") {
            copyOwnData(bindings, options.bindings);
        }
        const redactor = options.redactor && typeof options.redactor.redact === "function"
            ? options.redactor
            : null;
        const name = typeof options.name === "string" && options.name !== ""
            ? options.name
            : typeof options.target === "string" && options.target !== ""
                ? options.target
                : "vael";
        return new Logger(name, bindings, provider, options.level, redactor);
    }

    function setDefaultProvider(provider, opts) {
        return setProvider(logState, provider, opts, validateLogProvider);
    }
    function getDefaultProvider() {
        return publicProvider(logState);
    }
    function resetDefaultProvider() {
        return resetProvider(logState);
    }

    const logModule = freeze({
        __proto__: null,
        ConsoleProvider,
        LogLevel,
        MemoryProvider,
        NoopProvider,
        SecretRedactor,
        TelemetryError,
        createLogger,
        defineLogProvider,
        getDefaultProvider,
        resetDefaultProvider,
        setDefaultProvider,
    });

    // --------------------------------------------------------------- vael:trace
    const tracerProviderBrand = new WeakSet();
    const spanBrand = new WeakSet();
    const traceState = makeProviderState(() => new NoopTracerProvider(), "trace");

    function brandTracerProvider(provider) {
        weakAdd(tracerProviderBrand, provider);
        return provider;
    }
    function validateTracerProvider(provider) {
        if (!provider || typeof provider !== "object"
            || (typeof provider.onEnd !== "function" && typeof provider.onStart !== "function")) {
            throw typeErr("tracer provider must be an object with onEnd(spanRecord) and/or onStart(spanRecord)");
        }
        brandTracerProvider(provider);
        return provider;
    }
    function defineTracerProvider(spec) {
        if (!spec || typeof spec !== "object"
            || (typeof spec.onEnd !== "function" && typeof spec.onStart !== "function")) {
            throw typeErr("defineTracerProvider requires { onStart?(record), onEnd(record) }");
        }
        return brandTracerProvider({
            name: typeof spec.name === "string" ? spec.name : "custom-tracer-provider",
            onStart: typeof spec.onStart === "function" ? (r) => spec.onStart(r) : undefined,
            onEnd: typeof spec.onEnd === "function" ? (r) => spec.onEnd(r) : undefined,
            flush: typeof spec.flush === "function" ? () => spec.flush() : undefined,
            shutdown: typeof spec.shutdown === "function" ? () => spec.shutdown() : undefined,
        });
    }

    class NoopTracerProvider {
        constructor() {
            this.name = "noop";
            brandTracerProvider(this);
        }

        onStart() {}
        onEnd() {}
        flush() {}
        shutdown() {}
    }

    const memoryTracerBacking = new WeakMap();
    class MemoryTracerProvider {
        constructor() {
            this.name = "memory";
            weakMapSet(memoryTracerBacking, this, { items: [], bytes: 0 });
            brandTracerProvider(this);
        }

        get spans() {
            const backing = weakMapGet(memoryTracerBacking, this);
            return backing ? arraySlice(backing.items) : [];
        }

        onStart() {}

        onEnd(record) {
            if (!weakHas(tracerProviderBrand, this)) {
                throw typeErr("MemoryTracerProvider.onEnd requires a MemoryTracerProvider receiver");
            }
            const backing = weakMapGet(memoryTracerBacking, this);
            if (backing) pushBounded(backing, record);
        }

        flush() {}
        shutdown() {}
    }
    freeze(MemoryTracerProvider);
    freeze(MemoryTracerProvider.prototype);
    freeze(NoopTracerProvider);
    freeze(NoopTracerProvider.prototype);

    class ConsoleTracerProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "console";
            this._destination = options.destination !== undefined ? options.destination : "stderr";
            brandTracerProvider(this);
        }

        onStart() {}

        onEnd(record) {
            const line = `${nativeStringify({
                timestamp: new Date(dateNow()).toISOString(),
                kind: "span",
                name: record.name,
                trace_id: record.traceId,
                span_id: record.spanId,
                parent_span_id: record.parentSpanId,
                trace_flags: record.traceFlags,
                status: record.status,
                duration_ms: record.durationMs,
                attributes: record.attributes,
            })}\n`;
            const dest = this._destination;
            if (typeof dest === "function") dest(line);
            else if (dest && typeof dest === "object" && typeof dest.write === "function") dest.write(line);
            else printLine(line, dest !== "stdout");
        }

        flush() {}
        shutdown() {}
    }
    freeze(ConsoleTracerProvider);
    freeze(ConsoleTracerProvider.prototype);

    function activeStore() {
        const store = carrierGet();
        return store && store.__vaelTelemetrySpan === true ? store : null;
    }
    function activeContext() {
        const store = activeStore();
        if (!store) return null;
        return freeze({
            __proto__: null,
            traceId: store.context.traceId,
            spanId: store.context.spanId,
            traceFlags: store.context.traceFlags,
            tracestate: store.context.tracestate,
            parentSpanId: store.context.parentSpanId,
        });
    }
    function getActiveSpan() {
        const store = activeStore();
        return store ? store.span : null;
    }

    function isHexLower(text, length) {
        if (typeof text !== "string" || text.length !== length) return false;
        for (let i = 0; i < text.length; i += 1) {
            const c = text.charCodeAt(i);
            const digit = c >= 0x30 && c <= 0x39;
            const lower = c >= 0x61 && c <= 0x66;
            if (!digit && !lower) return false;
        }
        return true;
    }
    function hasControlChars(text) {
        for (let i = 0; i < text.length; i += 1) {
            const c = text.charCodeAt(i);
            if (c <= 0x20 || c === 0x7f) return true;
        }
        return false;
    }
    function isAllZero(text) {
        for (let i = 0; i < text.length; i += 1) if (text[i] !== "0") return false;
        return true;
    }

    function parseTraceparent(header) {
        if (typeof header !== "string") return null;
        // Tolerate optional surrounding whitespace from HTTP header folding,
        // then apply the strict W3C grammar to the remainder.
        const text = header.replace(/^[ \t]+|[ \t]+$/g, "");
        if (text.length !== 55) return null;
        if (hasControlChars(text)) return null;
        const parts = text.split("-");
        if (parts.length !== 4) return null;
        const [version, traceId, spanId, flags] = parts;
        if (version !== "00") return null;
        if (!isHexLower(traceId, 32) || isAllZero(traceId)) return null;
        if (!isHexLower(spanId, 16) || isAllZero(spanId)) return null;
        if (!isHexLower(flags, 2)) return null;
        const traceFlags = parseInt(flags, 16);
        return freeze({
            __proto__: null,
            version: "00",
            traceId,
            spanId,
            traceFlags,
            sampled: (traceFlags & 1) === 1,
        });
    }

    function isValidTracestateKey(key) {
        if (typeof key !== "string" || key.length === 0 || key.length > 256) return false;
        return /^[a-z][_0-9a-z\-*/]{0,255}$/.test(key)
            || /^[a-z0-9][_0-9a-z\-*/]{0,240}@[a-z][_0-9a-z\-*/]{0,13}$/.test(key);
    }
    function isValidTracestateValue(value) {
        if (typeof value !== "string" || value.length === 0 || value.length > 256) return false;
        if (value.includes("=")) return false;
        if (value.startsWith(" ") || value.startsWith("\t")
            || value.endsWith(" ") || value.endsWith("\t")) return false;
        for (let i = 0; i < value.length; i += 1) {
            const c = value.charCodeAt(i);
            const ok = (c >= 0x20 && c <= 0x2b) || (c >= 0x2d && c <= 0x3c)
                || (c >= 0x3d && c <= 0x7e);
            if (!ok || c === 0x3d) return false;
        }
        return true;
    }
    function parseTracestate(header) {
        if (header === undefined || header === null || header === "") return null;
        if (typeof header !== "string") return null;
        if (utf8ByteLength(header) > 512) return null;
        for (let i = 0; i < header.length; i += 1) {
            const c = header.charCodeAt(i);
            if (c === 0x7f || (c < 0x20 && c !== 0x09)) return null;
            if (c > 0x7e) return null;
        }
        const rawPairs = header.split(",");
        const out = create(null);
        let members = 0;
        for (const rawPair of rawPairs) {
            const pair = rawPair.replace(/^[ \t]+|[ \t]+$/g, "");
            if (pair === "") continue;
            members += 1;
            if (members > 32) return null;
            const eq = pair.indexOf("=");
            if (eq <= 0) return null;
            const key = pair.slice(0, eq);
            const value = pair.slice(eq + 1);
            if (!isValidTracestateKey(key)) return null;
            if (!isValidTracestateValue(value)) return null;
            if (hasOwn(out, key)) return null;
            out[key] = value;
        }
        if (members === 0) return null;
        return freeze(out);
    }
    // Returns a frozen tracestate object, undefined when absent, or null when invalid.
    function normalizeTracestate(input) {
        if (input === undefined || input === null) return undefined;
        if (typeof input === "string") return parseTracestate(input);
        if (typeof input !== "object" || Array.isArray(input)) return null;
        const keys = objectKeys(input);
        if (keys.length > 32) return null;
        const out = create(null);
        let total = 0;
        for (const key of keys) {
            if (!isValidTracestateKey(key)) return null;
            const entry = ownDataValue(input, key);
            if (entry.omit || !isValidTracestateValue(entry.value)) return null;
            if (hasOwn(out, key)) return null;
            total += key.length + 1 + entry.value.length + 1;
            if (total > 512) return null;
            out[key] = entry.value;
        }
        return keys.length === 0 ? undefined : freeze(out);
    }
    function serializeTracestate(state) {
        if (!state) return "";
        return objectKeys(state).map((k) => `${k}=${state[k]}`).join(",");
    }

    function formatTraceparent(ctx) {
        if (!ctx || typeof ctx !== "object") throw typeErr("formatTraceparent requires a trace context");
        const { traceId, spanId } = ctx;
        const traceFlags = ctx.traceFlags === undefined ? 1 : ctx.traceFlags;
        if (!isHexLower(traceId, 32) || isAllZero(traceId)) {
            throw typeErr("traceId must be 32 lowercase hex characters and non-zero");
        }
        if (!isHexLower(spanId, 16) || isAllZero(spanId)) {
            throw typeErr("spanId must be 16 lowercase hex characters and non-zero");
        }
        if (!Number.isInteger(traceFlags) || traceFlags < 0 || traceFlags > 255) {
            throw typeErr("traceFlags must be an integer in [0, 255]");
        }
        return `00-${traceId}-${spanId}-${traceFlags.toString(16).padStart(2, "0")}`;
    }

    function headerGet(headers, name) {
        if (!headers) return undefined;
        if (typeof headers.get === "function") {
            try {
                const value = headers.get(name);
                return value === null || value === undefined ? undefined : String(value);
            } catch {
                return undefined;
            }
        }
        if (Array.isArray(headers)) {
            for (const entry of headers) {
                if (Array.isArray(entry) && String(entry[0]).toLowerCase() === name) {
                    return entry[1] === undefined ? undefined : String(entry[1]);
                }
            }
            return undefined;
        }
        if (typeof headers === "object") {
            for (const key of objectKeys(headers)) {
                if (key.toLowerCase() === name) {
                    const value = headers[key];
                    return value === undefined ? undefined : String(value);
                }
            }
        }
        return undefined;
    }
    function headerSet(headers, name, value) {
        if (!headers || typeof headers !== "object") return;
        if (typeof headers.set === "function") {
            try {
                headers.set(name, value);
                return;
            } catch {
                // fall through to property assignment
            }
        }
        if (Array.isArray(headers)) {
            arrayPush(headers, [name, value]);
            return;
        }
        headers[name] = value;
    }

    function extractTraceContext(headers) {
        const traceparent = headerGet(headers, "traceparent");
        if (traceparent === undefined) return null;
        const parsed = parseTraceparent(traceparent);
        if (!parsed) return null;
        const tracestateRaw = headerGet(headers, "tracestate");
        const tracestate = tracestateRaw === undefined ? undefined : parseTracestate(tracestateRaw);
        return freeze({
            __proto__: null,
            version: parsed.version,
            traceId: parsed.traceId,
            spanId: parsed.spanId,
            parentSpanId: parsed.spanId,
            traceFlags: parsed.traceFlags,
            sampled: parsed.sampled,
            tracestate,
        });
    }

    // Mutates `headers` in place (via headers.set for Headers-like carriers,
    // tuple push for arrays, otherwise property assignment) and returns it.
    function injectTraceHeaders(headers, ctx) {
        const target = headers && typeof headers === "object" ? headers : {};
        const context = ctx || activeContext();
        if (!context) return target;
        let formatted;
        try {
            formatted = formatTraceparent(context);
        } catch {
            return target;
        }
        headerSet(target, "traceparent", formatted);
        const state = normalizeTracestate(context.tracestate);
        if (state) {
            const serialized = serializeTracestate(state);
            if (serialized) headerSet(target, "tracestate", serialized);
        }
        return target;
    }

    function normalizeStatus(status) {
        if (status === undefined || status === null) return { code: "unset", message: undefined };
        if (typeof status === "string") return { code: status, message: undefined };
        if (typeof status === "number") {
            const code = status === 2 ? "error" : status === 1 ? "ok" : "unset";
            return { code, message: undefined };
        }
        if (typeof status === "object") {
            let code = status.code;
            if (typeof code === "number") code = code === 2 ? "error" : code === 1 ? "ok" : "unset";
            if (typeof code !== "string" || code === "") code = "unset";
            return {
                code,
                message: typeof status.message === "string"
                    ? cleanMessage(status.message, defaultRedactor)
                    : undefined,
            };
        }
        return { code: "unset", message: undefined };
    }

    class Span {
        constructor(record) {
            this._record = record;
            weakAdd(spanBrand, this);
        }

        context() {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            const r = this._record;
            return freeze({
                __proto__: null,
                traceId: r.traceId,
                spanId: r.spanId,
                traceFlags: r.traceFlags,
                tracestate: r.tracestate,
                parentSpanId: r.parentSpanId,
            });
        }

        setAttribute(key, value) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (this._record.ended) return this;
            if (typeof key !== "string" || key === "") return this;
            const attrs = this._record.attributes;
            const safeKey = truncateBytesNoSuffix(key, 256);
            if (!hasOwn(attrs, safeKey)) {
                const count = objectKeys(attrs).length;
                if (count >= MAX_ATTRS) {
                    attrs.__truncated_attrs = true;
                    return this;
                }
                if (count >= MAX_ATTRS - 1 && safeKey !== "__truncated_attrs") {
                    attrs.__truncated_attrs = true;
                    return this;
                }
            }
            attrs[safeKey] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(value, 0, defaultRedactor);
            return this;
        }

        setAttributes(attributes) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (attributes && typeof attributes === "object") {
                const entries = ownDataValue(attributes, "__ignore__");
                void entries;
                for (const key of objectKeys(attributes)) this.setAttribute(key, attributes[key]);
            }
            return this;
        }

        addEvent(name, attributes) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (this._record.ended) return this;
            if (this._record.events.length >= 64) return this;
            arrayPush(this._record.events, {
                name: cleanMessage(String(name), defaultRedactor),
                timestamp: new Date(dateNow()).toISOString(),
                attributes: attributes ? boundedFields(attributes, defaultRedactor) : create(null),
            });
            return this;
        }

        setStatus(status) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (this._record.ended) return this;
            this._record.status = normalizeStatus(status);
            return this;
        }

        recordException(error) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (this._record.ended) return this;
            let message;
            let type;
            if (error && typeof error === "object") {
                message = typeof error.message === "string" ? error.message : String(error);
                type = typeof error.name === "string" ? error.name : "Error";
            } else {
                message = String(error);
                type = "Error";
            }
            this.addEvent("exception", {
                "exception.message": cleanMessage(message, defaultRedactor),
                "exception.type": stripControl(type),
            });
            this._record.status = { code: "error", message: cleanMessage(message, defaultRedactor) };
            return this;
        }

        run(fn) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (typeof fn !== "function") throw typeErr("span.run(fn) requires a function");
            const store = {
                __proto__: null,
                __vaelTelemetrySpan: true,
                span: this,
                context: this.context(),
            };
            return carrierRun(store, fn, undefined, []);
        }

        end() {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            const record = this._record;
            if (record.ended) return;
            record.ended = true;
            const now = dateNow();
            record.endTimeMs = now;
            record.durationMs = mathMax(0, now - record.startTimeMs);
            const snapshot = freeze({
                __proto__: null,
                name: record.name,
                kind: record.kind,
                traceId: record.traceId,
                spanId: record.spanId,
                parentSpanId: record.parentSpanId,
                traceFlags: record.traceFlags,
                tracestate: record.tracestate,
                status: freeze(objectAssign({}, record.status)),
                attributes: freeze(objectAssign(create(null), record.attributes)),
                events: freeze(arraySlice(record.events)),
                startTime: record.startTime,
                endTime: new Date(now).toISOString(),
                durationMs: record.durationMs,
            });
            const dispatch = currentDispatch(traceState);
            try {
                if (dispatch.onEnd) dispatch.onEnd(snapshot);
            } finally {
                emitToHost(
                    record.status && record.status.code === "error" ? "error" : "info",
                    record.name,
                    record.status && record.status.message ? record.status.message : record.name,
                );
            }
        }
    }
    if (symbolDispose) {
        defineProperty(Span.prototype, symbolDispose, {
            value: function disposeSpan() {
                this.end();
            },
            writable: true,
            configurable: true,
        });
    }
    Span.prototype[Symbol.toStringTag] = "VaelSpan";
    freeze(Span);
    freeze(Span.prototype);

    function resolveParent(opts) {
        const options = opts && typeof opts === "object" ? opts : {};
        if (hasOwn(options, "parent") && options.parent !== undefined) {
            const parent = options.parent;
            if (parent === null) return null;
            if (typeof parent === "string") return parseTraceparent(parent);
            if (typeof parent === "object") {
                if (typeof parent.context === "function") {
                    let ctx = null;
                    try { ctx = parent.context(); } catch { return null; }
                    return resolveParent({ parent: ctx });
                }
                if (typeof parent.traceId === "string" && typeof parent.spanId === "string") {
                    if (!isHexLower(parent.traceId, 32) || isAllZero(parent.traceId)) return null;
                    if (!isHexLower(parent.spanId, 16) || isAllZero(parent.spanId)) return null;
                    let flags = 1;
                    if (parent.traceFlags !== undefined) {
                        if (!Number.isInteger(parent.traceFlags)
                            || parent.traceFlags < 0 || parent.traceFlags > 255) return null;
                        flags = parent.traceFlags;
                    }
                    const state = normalizeTracestate(parent.tracestate);
                    return freeze({
                        __proto__: null,
                        traceId: parent.traceId,
                        spanId: parent.spanId,
                        parentSpanId: parent.parentSpanId
                            && typeof parent.parentSpanId === "string"
                            ? parent.parentSpanId
                            : parent.spanId,
                        traceFlags: flags,
                        sampled: (flags & 1) === 1,
                        tracestate: state || undefined,
                    });
                }
                return null;
            }
            return null;
        }
        if (options.traceparent) return parseTraceparent(options.traceparent);
        const active = activeContext();
        return active || null;
    }

    function startSpan(name, opts) {
        if (typeof name !== "string" || name === "") {
            throw typeErr("startSpan(name) requires a non-empty string name");
        }
        const options = opts && typeof opts === "object" ? opts : {};
        const parent = resolveParent(options);
        const traceId = parent ? parent.traceId : newTraceId();
        const spanId = newSpanId();
        let traceFlags = 1;
        if (parent && typeof parent.traceFlags === "number") traceFlags = parent.traceFlags;
        else if (options.sampled === false) traceFlags = 0;
        const record = {
            name: cleanMessage(name, defaultRedactor),
            kind: typeof options.kind === "string" ? options.kind : "internal",
            traceId,
            spanId,
            parentSpanId: parent ? parent.spanId : undefined,
            traceFlags,
            tracestate: parent ? parent.tracestate : normalizeTracestate(options.tracestate),
            attributes: create(null),
            events: [],
            status: { code: "unset", message: undefined },
            startTime: new Date(dateNow()).toISOString(),
            startTimeMs: dateNow(),
            endTimeMs: null,
            durationMs: null,
            ended: false,
        };
        const span = new Span(record);
        if (options.attributes && typeof options.attributes === "object") {
            span.setAttributes(options.attributes);
        }
        const dispatch = currentDispatch(traceState);
        if (dispatch.onStart) {
            dispatch.onStart(freeze({
                __proto__: null,
                name: record.name,
                kind: record.kind,
                traceId,
                spanId,
                parentSpanId: record.parentSpanId,
                traceFlags,
                attributes: freeze(objectAssign(create(null), record.attributes)),
                startTime: record.startTime,
            }));
        }
        return span;
    }

    function withSpan(name, optsOrFn, maybeFn) {
        let opts = {};
        let fn;
        if (typeof optsOrFn === "function") {
            fn = optsOrFn;
        } else {
            opts = optsOrFn && typeof optsOrFn === "object" ? optsOrFn : {};
            fn = maybeFn;
        }
        if (typeof fn !== "function") throw typeErr("withSpan requires a callback function");
        const span = startSpan(name, opts);
        const store = {
            __proto__: null,
            __vaelTelemetrySpan: true,
            span,
            context: span.context(),
        };
        let result;
        try {
            result = carrierRun(store, fn, undefined, [span]);
        } catch (error) {
            span.recordException(error);
            span.end();
            throw error;
        }
        if (result && typeof result.then === "function") {
            return result.then(
                (value) => {
                    span.end();
                    return value;
                },
                (error) => {
                    span.recordException(error);
                    span.end();
                    throw error;
                },
            );
        }
        span.end();
        return result;
    }

    function setTracerProvider(provider, opts) {
        return setProvider(traceState, provider, opts, validateTracerProvider);
    }
    function getTracerProvider() {
        return publicProvider(traceState);
    }

    let autoInstrumentation = null;
    let autoPropagateTo = [];
    const autoSpanStart = new WeakMap();
    const autoMetricDone = new WeakSet();

    function originOf(url) {
        if (typeof url !== "string") return "";
        const schemeEnd = url.indexOf("://");
        if (schemeEnd < 0) return "";
        const authStart = schemeEnd + 3;
        let authEnd = authStart;
        while (authEnd < url.length) {
            const c = url[authEnd];
            if (c === "/" || c === "?" || c === "#" || c <= " ") break;
            authEnd += 1;
        }
        let authority = url.slice(authStart, authEnd);
        const at = authority.lastIndexOf("@");
        if (at >= 0) authority = authority.slice(at + 1);
        return url.slice(0, schemeEnd).toLowerCase() + "://" + authority.toLowerCase();
    }

    function recordAutoMetrics(span, channelName, isError) {
        try {
            if (!span || weakHas(autoMetricDone, span)) return;
            weakAdd(autoMetricDone, span);
            const meter = getMeter("vael.auto-instrumentation");
            const durationMs = span._record && typeof span._record.durationMs === "number"
                ? span._record.durationMs
                : 0;
            meter.histogram("vael_auto_duration_seconds")
                .record(durationMs / 1000, { channel: String(channelName) });
            if (isError) {
                meter.counter("vael_auto_errors_total")
                    .add(1, { channel: String(channelName) });
            }
        } catch {
            // Metrics must never break instrumentation.
        }
    }

    function diagnosticsModule() {
        if (typeof host.getDiagnosticsChannelModule === "function") {
            try {
                const mod = host.getDiagnosticsChannelModule();
                if (mod && typeof mod === "object") return mod;
            } catch {
                // fall through to the global registry
            }
        }
        const stashed = globalThis[Symbol.for("vael.diagnosticsChannelModule")];
        return stashed && typeof stashed === "object" ? stashed : null;
    }

    function enableAutoInstrumentation(opts) {
        if (autoInstrumentation) return autoInstrumentation;
        const options = opts && typeof opts === "object" ? opts : {};
        autoPropagateTo = Array.isArray(options.propagateTo)
            ? options.propagateTo.filter((o) => typeof o === "string")
            : [];
        const mod = diagnosticsModule();
        const subscriptions = [];
        const channels = Array.isArray(options.channels) && options.channels.length > 0
            ? options.channels
            : ["vael:fetch", "vael:http", "vael:db", "vael:exec"];
        if (mod && typeof mod.TracingChannel === "function") {
            for (const channelName of channels) {
                try {
                    const channel = new mod.TracingChannel(String(channelName));
                    if (!channel || typeof channel.subscribe !== "function") continue;
                    const spanKey = "__vaelTelemetrySpanRecord";
                    const finishSpan = (message, isError) => {
                        const span = message && message[spanKey];
                        if (!span) return;
                        try {
                            if (isError) span.recordException(message.error || new NativeError(String(channelName)));
                        } catch { /* ignore */ }
                        span.end();
                        recordAutoMetrics(span, String(channelName), isError);
                    };
                    const handler = {
                        start(message) {
                            const msg = message && typeof message === "object" ? message : null;
                            if (!msg) return;
                            try {
                                const attrs = {
                                    "diagnostics.channel": String(channelName),
                                };
                                if (typeof msg.url === "string") {
                                    attrs.url = scrubUrlText(truncateBytesNoSuffix(msg.url, 2048));
                                }
                                if (typeof msg.method === "string") {
                                    attrs.method = truncateBytesNoSuffix(stripControl(msg.method), 64);
                                }
                                const span = startSpan(String(channelName), {
                                    kind: "client",
                                    attributes: attrs,
                                });
                                msg[spanKey] = span;
                                weakMapSet(autoSpanStart, span, dateNow());
                                if (autoPropagateTo.length > 0 && msg.headers
                                    && typeof msg.headers === "object" && typeof msg.url === "string") {
                                    const origin = originOf(msg.url);
                                    if (autoPropagateTo.includes(origin)) {
                                        injectTraceHeaders(msg.headers, span.context());
                                    }
                                }
                            } catch {
                                msg[spanKey] = null;
                            }
                        },
                        end(message) {
                            // traceSync sets context.result before publishing end;
                            // tracePromise publishes end before the async result,
                            // so only finish synchronous operations here and let
                            // asyncEnd/error finish asynchronous ones.
                            if (message && hasOwn(message, "result")) {
                                finishSpan(message, false);
                            }
                        },
                        asyncStart(message) {
                            // Span stays bound via the message record for the
                            // full async operation; asyncEnd finishes it.
                        },
                        asyncEnd(message) {
                            finishSpan(message, false);
                        },
                        error(message, error) {
                            if (message) message.error = message.error || error;
                            finishSpan(message, true);
                        },
                    };
                    channel.subscribe(handler);
                    arrayPush(subscriptions, { channel, handler, name: String(channelName) });
                } catch {
                    // Channel unavailable on this runtime; instrumentation is opt-in.
                }
            }
        }
        autoInstrumentation = freeze({
            __proto__: null,
            enabled: subscriptions.length > 0,
            channels: Object.freeze(subscriptions.map((s_) => s_.name)),
            disable() {
                return disableAutoInstrumentation();
            },
            _subscriptions: subscriptions,
        });
        return autoInstrumentation;
    }

    function disableAutoInstrumentation() {
        if (!autoInstrumentation) return false;
        const subs = autoInstrumentation._subscriptions || [];
        for (const sub of subs) {
            try {
                if (typeof sub.channel.unsubscribe === "function") {
                    sub.channel.unsubscribe(sub.handler);
                }
            } catch {
                // Unsubscribe is best-effort; state is cleared either way.
            }
        }
        autoInstrumentation = null;
        autoPropagateTo = [];
        return true;
    }

    const traceModule = freeze({
        __proto__: null,
        ConsoleTracerProvider,
        MemoryTracerProvider,
        NoopTracerProvider,
        activeContext,
        defineTracerProvider,
        disableAutoInstrumentation,
        enableAutoInstrumentation,
        extractTraceContext,
        formatTraceparent,
        getActiveSpan,
        getTracerProvider,
        injectTraceHeaders,
        parseTraceparent,
        parseTracestate,
        setTracerProvider,
        startSpan,
        withSpan,
    });

    // ------------------------------------------------------------ vael:metrics
    const MAX_INSTRUMENTS = 2048;
    const MAX_SERIES = 512;
    const MAX_LABELS = 16;
    const MAX_METERS = 512;
    const MAX_BUCKETS = 64;
    const PROM_NAME_RE = /^[a-zA-Z_:][a-zA-Z0-9_:]*$/;
    const PROM_LABEL_RE = /^[a-zA-Z_][a-zA-Z0-9_]*$/;
    const MAX_LABEL_KEY_BYTES = 64;
    const MAX_LABEL_VALUE_BYTES = 256;
    const DEFAULT_BUCKETS = [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1, 2.5, 5, 7.5, 10];

    const meterProviderBrand = new WeakSet();
    const meterState = makeProviderState(() => new NoopMeterProvider(), "meter");

    function brandMeterProvider(provider) {
        weakAdd(meterProviderBrand, provider);
        return provider;
    }
    function validateMeterProvider(provider) {
        if (!provider || typeof provider !== "object"
            || (typeof provider.onRecord !== "function" && typeof provider.snapshot !== "function")) {
            throw typeErr("meter provider must be an object with onRecord(sample) and/or snapshot()");
        }
        brandMeterProvider(provider);
        return provider;
    }
    function defineMeterProvider(spec) {
        if (!spec || typeof spec !== "object"
            || (typeof spec.onRecord !== "function" && typeof spec.snapshot !== "function")) {
            throw typeErr("defineMeterProvider requires { onRecord?(sample), snapshot?() }");
        }
        return brandMeterProvider({
            name: typeof spec.name === "string" ? spec.name : "custom-meter-provider",
            onRecord: typeof spec.onRecord === "function" ? (s) => spec.onRecord(s) : undefined,
            snapshot: typeof spec.snapshot === "function" ? () => spec.snapshot() : undefined,
            flush: typeof spec.flush === "function" ? () => spec.flush() : undefined,
            shutdown: typeof spec.shutdown === "function" ? () => spec.shutdown() : undefined,
        });
    }

    class NoopMeterProvider {
        constructor() {
            this.name = "noop";
            brandMeterProvider(this);
        }

        onRecord() {}
        snapshot() {
            return snapshotMetrics();
        }

        flush() {}
        shutdown() {}
    }

    const memoryMeterBacking = new WeakMap();
    class MemoryMeterProvider {
        constructor() {
            this.name = "memory";
            weakMapSet(memoryMeterBacking, this, { items: [], bytes: 0 });
            brandMeterProvider(this);
        }

        get samples() {
            const backing = weakMapGet(memoryMeterBacking, this);
            return backing ? arraySlice(backing.items) : [];
        }

        onRecord(sample) {
            if (!weakHas(meterProviderBrand, this)) {
                throw typeErr("MemoryMeterProvider.onRecord requires a MemoryMeterProvider receiver");
            }
            const backing = weakMapGet(memoryMeterBacking, this);
            if (backing) pushBounded(backing, sample);
        }

        snapshot() {
            return snapshotMetrics();
        }

        clear() {
            if (!weakHas(meterProviderBrand, this)) {
                throw typeErr("MemoryMeterProvider.clear requires a MemoryMeterProvider receiver");
            }
            const backing = weakMapGet(memoryMeterBacking, this);
            if (backing) {
                backing.items.length = 0;
                backing.bytes = 0;
            }
        }

        flush() {}
        shutdown() {}
    }
    freeze(MemoryMeterProvider);
    freeze(MemoryMeterProvider.prototype);
    freeze(NoopMeterProvider);
    freeze(NoopMeterProvider.prototype);

    class ConsoleMeterProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "console";
            this._destination = options.destination !== undefined ? options.destination : "stderr";
            brandMeterProvider(this);
        }

        onRecord() {}

        snapshot() {
            return snapshotMetrics();
        }

        flush() {
            const line = `${renderConsoleSummary(undefined, { format: "json" })}\n`;
            const dest = this._destination;
            if (typeof dest === "function") dest(line);
            else if (dest && typeof dest === "object" && typeof dest.write === "function") dest.write(line);
            else printLine(line, dest !== "stdout");
        }

        shutdown() {}
    }
    freeze(ConsoleMeterProvider);
    freeze(ConsoleMeterProvider.prototype);

    const registryStates = new WeakMap();
    function regState(registry) {
        let state = weakMapGet(registryStates, registry);
        if (!state) {
            state = {
                instruments: new Map(),
                meters: new Map(),
                cardinalityOverflow: 0,
                instrumentOverflow: 0,
            };
            weakMapSet(registryStates, registry, state);
        }
        return state;
    }
    const instrumentRegistryStates = registryStates;
    class MetricRegistry {
        constructor() {
            regState(this);
        }
    }
    freeze(MetricRegistry);
    freeze(MetricRegistry.prototype);
    const defaultRegistry = new MetricRegistry();

    function registryFrom(value) {
        if (!value) return defaultRegistry;
        if (value instanceof MetricRegistry) return value;
        const nested = value._registry || value.registry;
        if (nested instanceof MetricRegistry) return nested;
        return defaultRegistry;
    }

    function sanitizeLabelPart(text, maxBytes) {
        let cleaned = truncateUtf8(String(text), maxBytes);
        cleaned = stripControl(cleaned);
        cleaned = scrubUrlText(cleaned);
        cleaned = defaultRedactor.redact(cleaned);
        return truncateBytesNoSuffix(cleaned, maxBytes);
    }

    function sanitizeLabels(attrs) {
        const out = create(null);
        if (!attrs || typeof attrs !== "object") return out;
        const keys = objectKeys(attrs).sort();
        let count = 0;
        for (const rawKey of keys) {
            if (count >= MAX_LABELS) break;
            if (rawKey === "__overflow") continue;
            const entry = ownDataValue(attrs, rawKey);
            if (entry.omit) continue;
            const key = sanitizeLabelPart(rawKey, MAX_LABEL_KEY_BYTES);
            if (key === "" || key === "__proto__" || key === "__overflow") continue;
            if (!PROM_LABEL_RE.test(key)) continue;
            count += 1;
            const rawValue = entry.value;
            out[key] = sanitizeLabelPart(
                rawValue === undefined || rawValue === null ? "" : String(rawValue),
                MAX_LABEL_VALUE_BYTES,
            );
        }
        return out;
    }

    function seriesKeyOf(labels) {
        const keys = objectKeys(labels).sort();
        const pairs = [];
        for (const key of keys) arrayPush(pairs, [key, labels[key]]);
        return nativeStringify(pairs);
    }

    function newSeriesValue(type, buckets) {
        if (type === "histogram") {
            return {
                count: 0,
                sum: 0,
                min: Infinity,
                max: -Infinity,
                buckets: buckets.map((bound) => ({ bound, count: 0 })),
            };
        }
        return { value: 0 };
    }

    function notifySample(instrument, labels, value) {
        const dispatch = currentDispatch(meterState);
        if (dispatch.onRecord) {
            try {
                dispatch.onRecord({
                    meter: instrument.meter,
                    name: instrument.name,
                    type: instrument.type,
                    labels: objectAssign({}, labels),
                    value,
                    timestamp: new Date(dateNow()).toISOString(),
                });
            } catch {
                // Provider failures never break instrumentation call sites.
            }
        }
    }

    const instrumentBrand = new WeakSet();
    class Instrument {
        constructor(registry, meter, type, name, opts, noop) {
            defineProperty(this, "_registry", {
                value: registry, enumerable: false, writable: true, configurable: true,
            });
            this.meter = meter;
            this.type = type;
            this.name = name;
            this.description = opts && typeof opts.description === "string" ? opts.description : "";
            this.unit = opts && typeof opts.unit === "string" ? opts.unit : "";
            this._noop = noop === true;
            this._buckets = type === "histogram"
                ? normalizeBuckets(opts && opts.buckets)
                : null;
            this._series = new Map();
            this._callback = null;
            weakAdd(instrumentBrand, this);
            for (const priv of ["_series", "_callback", "_buckets", "_noop"]) {
                try {
                    defineProperty(this, priv, { enumerable: false });
                } catch { /* optional */ }
            }
        }

        _resolveSeries(attrs) {
            let labels = sanitizeLabels(attrs);
            let key = seriesKeyOf(labels);
            let series = mapGet(this._series, key);
            if (series) return { labels, entry: series };
            if (this._series.size >= MAX_SERIES - 1) {
                regState(this._registry).cardinalityOverflow += 1;
                labels = create(null);
                labels.__overflow = "true";
                key = seriesKeyOf(labels);
                series = mapGet(this._series, key);
                if (!series) {
                    series = newSeriesValue(this.type, this._buckets || DEFAULT_BUCKETS);
                    mapSet(this._series, key, { labels, data: series });
                }
                return { labels, entry: mapGet(this._series, key) };
            }
            series = newSeriesValue(this.type, this._buckets || DEFAULT_BUCKETS);
            const entry = { labels, data: series };
            mapSet(this._series, key, entry);
            return { labels, entry };
        }

        _recordValue(value, attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            if (this._noop || !nativeIsFinite(value)) return;
            const { entry } = this._resolveSeries(attrs);
            const data = entry.data;
            if (this.type === "counter") {
                if (value < 0) return;
                data.value += value;
            } else if (this.type === "upDownCounter" || this.type === "gauge"
                || this.type === "observableGauge") {
                if (this.type === "gauge" || this.type === "observableGauge") data.value = value;
                else data.value += value;
            } else if (this.type === "histogram") {
                data.count += 1;
                data.sum += value;
                if (value < data.min) data.min = value;
                if (value > data.max) data.max = value;
                for (const bucket of data.buckets) {
                    if (value <= bucket.bound) bucket.count += 1;
                }
            }
            notifySample(this, entry.labels, value);
        }

        add(value, attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            if (this.type === "counter" || this.type === "upDownCounter") {
                this._recordValue(value === undefined ? 1 : value, attrs);
            } else {
                this._recordValue(value, attrs);
            }
            return this;
        }

        record(value, attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            this._recordValue(value, attrs);
            return this;
        }

        observe(value, attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            this._recordValue(value, attrs);
            return this;
        }

        bind(attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            const instrument = this;
            const labels = attrs;
            return freeze({
                __proto__: null,
                add(value) {
                    instrument.add(value, labels);
                },
                record(value) {
                    instrument.record(value, labels);
                },
                observe(value) {
                    instrument.record(value, labels);
                },
            });
        }
    }

    function normalizeBuckets(buckets) {
        if (!Array.isArray(buckets) || buckets.length === 0) return DEFAULT_BUCKETS.slice();
        const sorted = buckets.filter((b) => nativeIsFinite(b)).sort((a, b) => a - b);
        const clean = [];
        for (const b of sorted) {
            if (clean.length === 0 || clean[clean.length - 1] !== b) arrayPush(clean, b);
            if (clean.length >= MAX_BUCKETS) break;
        }
        return clean.length > 0 ? clean : DEFAULT_BUCKETS.slice();
    }

    function obtainInstrument(registry, meter, type, name, opts) {
        if (typeof name !== "string" || name === "") {
            throw typeErr(`${type} requires a non-empty string name`);
        }
        if (!PROM_NAME_RE.test(name)) {
            throw typeErr(`invalid metric name: ${name}`);
        }
        const rst = regState(registry);
        const key = nativeStringify([meter, type, name]);
        let instrument = mapGet(rst.instruments, key);
        if (instrument) return instrument;
        if (rst.instruments.size >= MAX_INSTRUMENTS) {
            rst.instrumentOverflow += 1;
            return new Instrument(registry, meter, type, name, opts, true);
        }
        instrument = new Instrument(registry, meter, type, name, opts, false);
        mapSet(rst.instruments, key, instrument);
        return instrument;
    }

    const meterBrand = new WeakSet();
    class Meter {
        constructor(registry, name, opts) {
            defineProperty(this, "_registry", {
                value: registry, enumerable: false, writable: true, configurable: true,
            });
            this.name = name;
            this.description = opts && typeof opts.description === "string" ? opts.description : "";
            this.version = opts && typeof opts.version === "string" ? opts.version : undefined;
            weakAdd(meterBrand, this);
        }
        _assertBrand() {
            if (!weakHas(meterBrand, this)) throw typeErr("Meter method requires a Meter receiver");
        }

        counter(name, opts) {
            this._assertBrand();
            return obtainInstrument(this._registry, this.name, "counter", name, opts);
        }

        upDownCounter(name, opts) {
            this._assertBrand();
            return obtainInstrument(this._registry, this.name, "upDownCounter", name, opts);
        }

        gauge(name, opts) {
            this._assertBrand();
            return obtainInstrument(this._registry, this.name, "gauge", name, opts);
        }

        histogram(name, opts) {
            this._assertBrand();
            return obtainInstrument(this._registry, this.name, "histogram", name, opts);
        }

        observableGauge(name, callback, opts) {
            this._assertBrand();
            const instrument = obtainInstrument(
                this._registry, this.name, "observableGauge", name, opts,
            );
            if (typeof callback === "function") instrument._callback = callback;
            return instrument;
        }
    }

    freeze(Meter);
    freeze(Meter.prototype);
    freeze(Instrument);
    freeze(Instrument.prototype);

    function createMeter(name, opts) {
        const meterName = typeof name === "string" && name !== "" ? name : "default";
        return new Meter(defaultRegistry, meterName, opts);
    }
    function getMeter(name, opts) {
        const meterName = typeof name === "string" && name !== "" ? name : "default";
        const rst = regState(defaultRegistry);
        let meter = mapGet(rst.meters, meterName);
        if (!meter) {
            meter = new Meter(defaultRegistry, meterName, opts);
            if (rst.meters.size < MAX_METERS) mapSet(rst.meters, meterName, meter);
        }
        return meter;
    }

    function setMeterProvider(provider, opts) {
        return setProvider(meterState, provider, opts, validateMeterProvider);
    }
    function getMeterProvider() {
        return publicProvider(meterState);
    }

    function collectObservableSeries(instrument) {
        const collected = new Map();
        if (typeof instrument._callback !== "function") return collected;
        const observer = {
            record(value, attrs) {
                if (!nativeIsFinite(value)) return;
                let labels = sanitizeLabels(attrs);
                let key = seriesKeyOf(labels);
                if (!mapHas(collected, key) && collected.size >= MAX_SERIES - 1) {
                    labels = create(null);
                    labels.__overflow = "true";
                    key = seriesKeyOf(labels);
                }
                mapSet(collected, key, { labels, value });
            },
            observe(value, attrs) {
                this.record(value, attrs);
            },
            add(value, attrs) {
                this.record(value, attrs);
            },
        };
        try {
            instrument._callback(observer);
        } catch {
            // Observable callbacks must never break rendering.
        }
        return collected;
    }

    function instrumentSnapshot(registry) {
        const out = [];
        const instruments = Array.from(regState(registry).instruments.values()).sort((a, b) => {
            if (a.meter !== b.meter) return a.meter < b.meter ? -1 : 1;
            if (a.name !== b.name) return a.name < b.name ? -1 : 1;
            return a.type < b.type ? -1 : 1;
        });
        for (const instrument of instruments) {
            const seriesOut = [];
            if (instrument.type === "observableGauge") {
                const collected = collectObservableSeries(instrument);
                const keys = Array.from(collected.keys()).sort();
                for (const key of keys) {
                    const entry = collected.get(key);
                    arrayPush(seriesOut, {
                        labels: objectAssign({}, entry.labels),
                        value: entry.value,
                    });
                }
            } else {
                const keys = Array.from(instrument._series.keys()).sort();
                for (const key of keys) {
                    const entry = instrument._series.get(key);
                    if (instrument.type === "histogram") {
                        const d = entry.data;
                        arrayPush(seriesOut, {
                            labels: objectAssign({}, entry.labels),
                            count: d.count,
                            sum: d.sum,
                            min: d.count > 0 ? d.min : null,
                            max: d.count > 0 ? d.max : null,
                            buckets: d.buckets.map((b) => ({
                                bound: b.bound === Infinity ? "+Inf" : b.bound,
                                count: b.count,
                            })),
                        });
                    } else {
                        arrayPush(seriesOut, {
                            labels: objectAssign({}, entry.labels),
                            value: entry.data.value,
                        });
                    }
                }
            }
            arrayPush(out, {
                meter: instrument.meter,
                name: instrument.name,
                type: instrument.type,
                description: instrument.description,
                unit: instrument.unit,
                series: seriesOut,
            });
        }
        return out;
    }

    function snapshotMetrics(registryArg) {
        const registry = registryFrom(registryArg);
        return {
            timestamp: new Date(dateNow()).toISOString(),
            instruments: instrumentSnapshot(registry),
            overflow: {
                cardinality: regState(registry).cardinalityOverflow,
                instruments: regState(registry).instrumentOverflow,
            },
        };
    }

    function escapeLabelValue(value) {
        return String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\n");
    }
    function prometheusLabels(labels, extra) {
        const merged = objectAssign({}, labels);
        if (extra) objectAssign(merged, extra);
        const keys = objectKeys(merged).filter((k) => PROM_LABEL_RE.test(k)).sort();
        if (keys.length === 0) return "";
        return `{${keys.map((k) => `${k}="${escapeLabelValue(merged[k])}"`).join(",")}}`;
    }
    function formatMetricValue(value) {
        if (value === null || value === undefined) return "0";
        return String(value);
    }

    function renderPrometheus(registryArg) {
        const registry = registryFrom(registryArg);
        const rst = regState(registry);
        const snapshot = instrumentSnapshot(registry);
        let out = "";
        for (const instrument of snapshot) {
            if (!PROM_NAME_RE.test(instrument.name)) continue;
            const promType = instrument.type === "histogram"
                ? "histogram"
                : instrument.type === "gauge" || instrument.type === "observableGauge"
                    ? "gauge"
                    : "counter";
            if (instrument.description) out += `# HELP ${instrument.name} ${instrument.description.replace(/\n/g, " ")}\n`;
            out += `# TYPE ${instrument.name} ${promType}\n`;
            for (const series of instrument.series) {
                if (instrument.type === "histogram") {
                    for (const bucket of series.buckets) {
                        const bound = bucket.bound === "+Inf" ? "+Inf" : String(bucket.bound);
                        out += `${instrument.name}_bucket${prometheusLabels(series.labels, { le: bound })} ${bucket.count}\n`;
                    }
                    out += `${instrument.name}_sum${prometheusLabels(series.labels)} ${series.sum}\n`;
                    out += `${instrument.name}_count${prometheusLabels(series.labels)} ${series.count}\n`;
                } else {
                    out += `${instrument.name}${prometheusLabels(series.labels)} ${formatMetricValue(series.value)}\n`;
                }
            }
        }
        if (rst.cardinalityOverflow > 0 || rst.instrumentOverflow > 0) {
            out += "# TYPE vaelx_telemetry_metric_cardinality_overflow_total counter\n";
            out += `vaelx_telemetry_metric_cardinality_overflow_total ${rst.cardinalityOverflow}\n`;
            out += "# TYPE vaelx_telemetry_metric_overflow_instruments_total counter\n";
            out += `vaelx_telemetry_metric_overflow_instruments_total ${rst.instrumentOverflow}\n`;
        }
        return out;
    }

    function renderConsoleSummary(registryArg, optsArg) {
        let registry = registryArg;
        let opts = optsArg;
        if (registryArg && typeof registryArg === "object"
            && (registryArg.format === "pretty" || registryArg.format === "json"
                || registryArg.format === "ndjson")
            && !(registryArg instanceof MetricRegistry)
            && !registryArg._registry && !registryArg.registry) {
            opts = registryArg;
            registry = undefined;
        }
        const options = opts && typeof opts === "object" ? opts : {};
        const snapshot = snapshotMetrics(registry);
        if (options.format === "json" || options.format === "ndjson") {
            return nativeStringify({
                timestamp: snapshot.timestamp,
                kind: "metrics_summary",
                instruments: snapshot.instruments,
                overflow: snapshot.overflow,
            });
        }
        const lines = [`metrics_summary ${snapshot.timestamp}`];
        for (const instrument of snapshot.instruments) {
            for (const series of instrument.series) {
                const labels = prometheusLabels(series.labels);
                if (instrument.type === "histogram") {
                    arrayPush(lines, `${instrument.name}${labels} count=${series.count} sum=${series.sum} min=${series.min} max=${series.max}`);
                } else {
                    arrayPush(lines, `${instrument.name}${labels} ${series.value}`);
                }
            }
        }
        if (snapshot.overflow.cardinality > 0) {
            arrayPush(lines, `vaelx_telemetry_metric_cardinality_overflow_total ${snapshot.overflow.cardinality}`);
        }
        if (snapshot.overflow.instruments > 0) {
            arrayPush(lines, `vaelx_telemetry_metric_overflow_instruments_total ${snapshot.overflow.instruments}`);
        }
        return `${lines.join("\n")}\n`;
    }

    const metricsModule = freeze({
        __proto__: null,
        ConsoleMeterProvider,
        MemoryMeterProvider,
        NoopMeterProvider,
        createMeter,
        defineMeterProvider,
        getMeter,
        getMeterProvider,
        renderConsoleSummary,
        renderPrometheus,
        setMeterProvider,
        snapshotMetrics,
    });

    return freeze({
        __proto__: null,
        log: logModule,
        trace: traceModule,
        metrics: metricsModule,
    });
}
