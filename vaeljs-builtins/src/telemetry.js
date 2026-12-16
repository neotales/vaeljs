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
    const nativeStringify = JSON.stringify;
    const nativeParse = JSON.parse;
    const nativeIsFinite = Number.isFinite;
    const mathFloor = Math.floor;
    const mathMax = Math.max;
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
            this.name = "TelemetryError";
            this.code = String(code);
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

    function promiseHookRegistry() {
        const registryKey = Symbol.for("vael.telemetry.promiseHooks");
        const existing = globalThis[registryKey];
        if (existing && typeof existing.register === "function") return existing;
        const subs = [];
        const states = new WeakMap();
        const stack = [];
        const registry = {
            register(capture, restore) {
                arrayPush(subs, { capture, restore });
            },
            __init(promise) {
                const m = create(null);
                let anyActive = false;
                for (let i = 0; i < subs.length; i += 1) {
                    m[i] = subs[i].capture();
                    if (m[i] !== undefined) anyActive = true;
                }
                states.set(promise, m);
                // QuickJS exposes no reaction-job hook, so while a context
                // is active we register a restore reaction at creation time.
                // It runs before user reactions (registered later) and
                // re-queues the previous context behind them. The guard
                // prevents recursive injection for the derived promise.
                if (anyActive && registry.__vaelInject === true && !registry.__vaelInjecting
                    && promise && typeof promise.then === "function") {
                    registry.__vaelInjecting = true;
                    try {
                        const restore = () => {
                            const prevs = new Array(subs.length);
                            for (let i = 0; i < subs.length; i += 1) {
                                prevs[i] = subs[i].restore(m[i]);
                            }
                            const reset = () => {
                                // Only unwind when this context is still the
                                // ambient one; a later branch restore must not
                                // be clobbered by an earlier branch's reset.
                                for (let i = subs.length - 1; i >= 0; i -= 1) {
                                    if (subs[i].capture() === m[i]) subs[i].restore(prevs[i]);
                                }
                            };
                            if (typeof globalThis.queueMicrotask === "function") {
                                globalThis.queueMicrotask(reset);
                            } else {
                                Promise.resolve().then(reset);
                            }
                        };
                        promise.then(restore, restore);
                    } catch {
                        // Injection is best-effort context propagation.
                    } finally {
                        registry.__vaelInjecting = false;
                    }
                }
            },
            __before(promise) {
                const m = states.get(promise);
                if (!m) {
                    arrayPush(stack, null);
                    return;
                }
                const prevs = new Array(subs.length);
                for (let i = 0; i < subs.length; i += 1) {
                    prevs[i] = subs[i].restore(m[i]);
                }
                arrayPush(stack, prevs);
            },
            __after() {
                const prevs = stack.pop();
                if (!prevs) return;
                for (let i = subs.length - 1; i >= 0; i -= 1) {
                    subs[i].restore(prevs[i]);
                }
            },
        };
        defineProperty(globalThis, registryKey, {
            value: registry,
            configurable: true,
            writable: true,
        });
        return registry;
    }

    function installPromiseHookCarrier() {
        if (host.nativePromiseHooks === true) {
            const registry = promiseHookRegistry();
            registry.__vaelInject = true;
            registry.register(
                () => currentCtx,
                (saved) => {
                    const prev = currentCtx;
                    currentCtx = saved;
                    return prev;
                },
            );
            return true;
        }
        if (typeof host.setPromiseHooks !== "function") return false;
        try {
            const registry = promiseHookRegistry();
            registry.__vaelInject = false;
            registry.register(
                () => currentCtx,
                (saved) => {
                    const prev = currentCtx;
                    currentCtx = saved;
                    return prev;
                },
            );
            if (!registry.__vaelHookInstalled) {
                registry.__vaelHookInstalled = true;
                host.setPromiseHooks(
                    (promise) => registry.__init(promise),
                    (promise) => registry.__before(promise),
                    (promise) => registry.__after(promise),
                    null,
                );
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
        "session_token", "bearer",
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
                // Drop a CSI/escape sequence entirely.
                let j = i + 1;
                if (text[j] === "[") {
                    j += 1;
                    while (j < text.length) {
                        const c = text.charCodeAt(j);
                        j += 1;
                        if (c >= 0x40 && c <= 0x7e) break;
                    }
                    i = j - 1;
                }
                continue;
            }
            if (code < 0x20 || code === 0x7f) {
                out += code === 0x09 ? "\t" : " ";
                continue;
            }
            out += text[i];
        }
        return out;
    }

    function truncateUtf8(text, maxBytes) {
        if (text.length <= maxBytes) return text;
        const suffix = "...[truncated]";
        let end = maxBytes;
        // Stay on a UTF-8 byte boundary conservatively for ASCII payloads and
        // in UTF-16 code units otherwise; never split a surrogate pair.
        if (end > 0) {
            const code = text.charCodeAt(end - 1);
            if (code >= 0xd800 && code <= 0xdbff) end -= 1;
        }
        return text.slice(0, mathMax(0, end - suffix.length)) + suffix;
    }

    function scrubUrlText(text) {
        let out = text.replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)[^/\s:@]+:[^/\s@]*@/g, `$1${REDACTED}@`);
        out = out.replace(
            /([?&](?:token|api[_-]?key|apikey|secret|password|passwd|sig|signature|access_token|auth|credential|session)[^=&\s]*=)[^&\s]*/gi,
            `$1${REDACTED}`,
        );
        return out;
    }

    class SecretRedactor {
        constructor(secrets) {
            this._secrets = [];
            if (secrets !== undefined) {
                const list = Array.isArray(secrets) ? secrets : [secrets];
                for (const secret of list) this.register(secret);
            }
        }

        register(secret) {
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
            if (typeof text !== "string") return text;
            let out = text;
            for (const secret of this._secrets) {
                if (out.includes(secret)) out = out.split(secret).join(REDACTED);
            }
            return out;
        }

        scrubValue(value, depth) {
            return redactValue(value, depth || 0, this);
        }
    }
    SecretRedactor.prototype.toString = function secretRedactorToString() {
        return "SecretRedactor([redacted])";
    };

    const defaultRedactor = new SecretRedactor();

    function isSensitiveKey(key) {
        const lower = String(key).toLowerCase();
        if (ALLOWED_KEYS.has(lower)) return false;
        return SENSITIVE_KEYS.has(lower);
    }

    function redactValue(value, depth, redactor) {
        if (typeof value === "string") {
            let out = value;
            if (redactor) out = redactor.redact(out);
            out = scrubUrlText(out);
            return truncateUtf8(out, MAX_STRING_BYTES);
        }
        if (value === null || typeof value !== "object") return value;
        if (depth >= 5) return value;
        if (Array.isArray(value)) {
            const out = [];
            for (let i = 0; i < value.length; i += 1) {
                arrayPush(out, redactValue(value[i], depth + 1, redactor));
            }
            return out;
        }
        const out = create(null);
        const keys = objectKeys(value);
        let count = 0;
        for (const key of keys) {
            if (count >= MAX_ATTRS) break;
            count += 1;
            if (key === "__proto__" || key === "prototype" || key === "constructor") continue;
            out[key] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(value[key], depth + 1, redactor);
        }
        return out;
    }

    function boundedFields(source, redactor) {
        const out = create(null);
        if (!source || typeof source !== "object") return out;
        const keys = objectKeys(source);
        let truncated = false;
        let lastKey = null;
        for (const key of keys) {
            if (objectKeys(out).length >= MAX_ATTRS) {
                truncated = true;
                break;
            }
            if (key === "__proto__" || key === "prototype" || key === "constructor") continue;
            out[key] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(source[key], 0, redactor || defaultRedactor);
            lastKey = key;
        }
        if (truncated) {
            if (objectKeys(out).length >= MAX_ATTRS && lastKey !== null) delete out[lastKey];
            out.__truncated_attrs = true;
        }
        return out;
    }

    function cleanMessage(message, redactor) {
        let out = typeof message === "string" ? message : String(message);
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
    function makeProviderState(defaultFactory) {
        return {
            provider: null,
            locked: hostLockedInitially,
            veto: null,
            defaultFactory,
        };
    }
    function currentProvider(state) {
        if (!state.provider) state.provider = state.defaultFactory();
        return state.provider;
    }
    function setProvider(state, provider, opts, validate) {
        if (state.locked) {
            throw new TelemetryError(
                "VAEL_TELEMETRY_PROVIDER_LOCKED",
                "telemetry provider is locked",
            );
        }
        const options = opts && typeof opts === "object" ? opts : {};
        // A veto supplied with this call governs future changes; only a
        // previously stored veto gates the current replacement.
        const veto = state.veto;
        const current = currentProvider(state);
        if (veto && veto(provider, current) === false) {
            throw new TelemetryError(
                "VAEL_TELEMETRY_PROVIDER_VETOED",
                "telemetry provider change vetoed",
            );
        }
        validate(provider);
        state.provider = provider;
        if (typeof options.veto === "function") state.veto = options.veto;
        if (options.lock === true) state.locked = true;
        return provider;
    }
    function resetProvider(state) {
        if (state.locked) {
            throw new TelemetryError(
                "VAEL_TELEMETRY_PROVIDER_LOCKED",
                "telemetry provider is locked",
            );
        }
        state.provider = state.defaultFactory();
        state.veto = null;
        return state.provider;
    }

    // ---------------------------------------------------------------- vael:log
    const logProviderBrand = new WeakSet();
    const loggerBrand = new WeakSet();
    const logState = makeProviderState(() => new ConsoleProvider());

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

    class MemoryProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "memory";
            this.level = options.level !== undefined ? options.level : "trace";
            this.records = [];
            brandLogProvider(this);
        }

        emit(record) {
            arrayPush(this.records, record);
            if (this.records.length > 10000) arraySplice(this.records, 0, 1);
        }

        clear() {
            this.records.length = 0;
        }

        flush() {}
        shutdown() {}
    }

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

    function providerLevelRank(provider) {
        if (!provider) return LEVEL_RANKS.trace;
        return levelRank(provider.level, LEVEL_RANKS.trace);
    }

    class Logger {
        constructor(name, bindings, provider, level) {
            this._name = name;
            this._bindings = bindings || create(null);
            this._provider = provider || null;
            this._level = level;
            weakAdd(loggerBrand, this);
        }

        get name() {
            return this._name;
        }

        _effectiveProvider() {
            return this._provider || currentProvider(logState);
        }

        _enabledRank(rank) {
            const own = levelRank(this._level, LEVEL_RANKS.trace);
            const provided = providerLevelRank(this._effectiveProvider());
            return rank >= own && rank >= provided;
        }

        isLevelEnabled(level) {
            const rank = levelRank(level, NaN);
            if (rank !== rank) throw typeErr(`unknown log level: ${String(level)}`);
            return this._enabledRank(rank);
        }

        child(bindings) {
            const merged = create(null);
            objectAssign(merged, this._bindings);
            if (bindings && typeof bindings === "object") objectAssign(merged, bindings);
            return new Logger(this._name, merged, this._provider, this._level);
        }

        _emit(rank, msgOrThunk, fieldsArg) {
            // Zero-cost fast path: numeric rank check before thunk, lazy
            // bindings, redaction, or any host crossing.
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
                const binding = this._bindings[key];
                const value = typeof binding === "function" ? binding() : binding;
                if (value !== undefined) merged[key] = value;
            }
            if (callFields && typeof callFields === "object") objectAssign(merged, callFields);
            const store = carrierGet();
            const record = {
                timestamp: new Date(dateNow()).toISOString(),
                level: levelName(rank),
                target: this._name,
                logger: this._name,
                message: cleanMessage(message === undefined ? "" : message, defaultRedactor),
                fields: boundedFields(merged, defaultRedactor),
            };
            const spanCtx = store && store.__vaelTelemetrySpan === true ? store.context : null;
            if (spanCtx) {
                record.trace_id = spanCtx.traceId;
                record.span_id = spanCtx.spanId;
                record.trace_flags = spanCtx.traceFlags;
            }
            const provider = this._effectiveProvider();
            if (!this._enabledRank(rank)) return;
            provider.emit(record);
        }

        trace(message, fields) { this._emit(LEVEL_RANKS.trace, message, fields); }
        debug(message, fields) { this._emit(LEVEL_RANKS.debug, message, fields); }
        info(message, fields) { this._emit(LEVEL_RANKS.info, message, fields); }
        warn(message, fields) { this._emit(LEVEL_RANKS.warn, message, fields); }
        error(message, fields) { this._emit(LEVEL_RANKS.error, message, fields); }
    }

    function createLogger(opts) {
        const options = opts && typeof opts === "object" ? opts : {};
        let provider = null;
        if (options.provider !== undefined && options.provider !== null) {
            provider = validateLogProvider(options.provider);
        }
        const bindings = create(null);
        if (options.bindings && typeof options.bindings === "object") {
            objectAssign(bindings, options.bindings);
        }
        const name = typeof options.name === "string" && options.name !== ""
            ? options.name
            : typeof options.target === "string" && options.target !== ""
                ? options.target
                : "vael";
        return new Logger(name, bindings, provider, options.level);
    }

    function setDefaultProvider(provider, opts) {
        return setProvider(logState, provider, opts, validateLogProvider);
    }
    function getDefaultProvider() {
        return currentProvider(logState);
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
    const traceState = makeProviderState(() => new NoopTracerProvider());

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

    class MemoryTracerProvider {
        constructor() {
            this.name = "memory";
            this.spans = [];
            brandTracerProvider(this);
        }

        onStart() {}

        onEnd(record) {
            arrayPush(this.spans, record);
            if (this.spans.length > 10000) arraySplice(this.spans, 0, 1);
        }

        flush() {}
        shutdown() {}
    }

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

    function parseTracestate(header) {
        if (header === undefined || header === null || header === "") return null;
        if (typeof header !== "string") return null;
        if (header.length > 512) return null;
        if (hasControlChars(header.replace(/ /g, ""))) {
            const compact = header.replace(/[ \t]/g, "");
            if (hasControlChars(compact)) return null;
        }
        const rawPairs = header.split(",");
        if (rawPairs.length > 32) return null;
        const out = create(null);
        for (const rawPair of rawPairs) {
            const pair = rawPair.replace(/^[ \t]+|[ \t]+$/g, "");
            if (pair === "") return null;
            const eq = pair.indexOf("=");
            if (eq <= 0) return null;
            const key = pair.slice(0, eq);
            const value = pair.slice(eq + 1);
            if (key.length > 256 || value.length > 256 || value === "") return null;
            if (!/^[a-z][_0-9a-z\-*/]{0,255}$/.test(key)
                && !/^[a-z0-9][_0-9a-z\-*/]{0,240}@[a-z][_0-9a-z\-*/]{0,13}$/.test(key)) {
                return null;
            }
            if (value.endsWith(" ") || value.endsWith("\t")) return null;
            for (let i = 0; i < value.length; i += 1) {
                const c = value.charCodeAt(i);
                const ok = (c >= 0x20 && c <= 0x2b) || (c >= 0x2d && c <= 0x3c)
                    || (c >= 0x3d && c <= 0x7e);
                if (!ok) return null;
            }
            if (hasOwn(out, key)) return null;
            out[key] = value;
        }
        return freeze(out);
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
        if (context.tracestate) {
            const state = typeof context.tracestate === "string"
                ? context.tracestate
                : objectKeys(context.tracestate)
                    .map((k) => `${k}=${context.tracestate[k]}`)
                    .join(",");
            if (state) headerSet(target, "tracestate", state);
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
                message: typeof status.message === "string" ? status.message : undefined,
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
            if (this._record.ended) return this;
            if (typeof key !== "string" || key === "") return this;
            this._record.attributes[key] = isSensitiveKey(key)
                ? REDACTED
                : redactValue(value, 0, defaultRedactor);
            return this;
        }

        setAttributes(attributes) {
            if (attributes && typeof attributes === "object") {
                for (const key of objectKeys(attributes)) this.setAttribute(key, attributes[key]);
            }
            return this;
        }

        addEvent(name, attributes) {
            if (this._record.ended) return this;
            arrayPush(this._record.events, {
                name: cleanMessage(String(name), defaultRedactor),
                timestamp: new Date(dateNow()).toISOString(),
                attributes: attributes ? boundedFields(attributes, defaultRedactor) : create(null),
            });
            return this;
        }

        setStatus(status) {
            if (this._record.ended) return this;
            this._record.status = normalizeStatus(status);
            return this;
        }

        recordException(error) {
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
            const provider = currentProvider(traceState);
            if (provider && typeof provider.onEnd === "function") provider.onEnd(snapshot);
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

    function resolveParent(opts) {
        if (opts && typeof opts.parent === "string") return parseTraceparent(opts.parent);
        if (opts && opts.parent && typeof opts.parent === "object") {
            const p = opts.parent;
            if (typeof p.traceId === "string" && typeof p.spanId === "string") return p;
            if (typeof p.context === "function") return resolveParent({ parent: p.context() });
            return null;
        }
        if (opts && opts.traceparent) return parseTraceparent(opts.traceparent);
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
            tracestate: parent ? parent.tracestate : options.tracestate,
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
        const provider = currentProvider(traceState);
        if (provider && typeof provider.onStart === "function") {
            provider.onStart(freeze({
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
        return currentProvider(traceState);
    }

    let autoInstrumentation = null;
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
                    const handler = {
                        start(message) {
                            const msg = message && typeof message === "object" ? message : null;
                            if (!msg) return;
                            try {
                                msg[spanKey] = startSpan(String(channelName), {
                                    kind: "client",
                                    attributes: {
                                        "diagnostics.channel": String(channelName),
                                    },
                                });
                            } catch {
                                msg[spanKey] = null;
                            }
                        },
                        end(message) {
                            const span = message && message[spanKey];
                            if (span && typeof span.end === "function") span.end();
                        },
                        asyncStart(message) {
                            // The span created in `start` remains bound to the
                            // async store by TracingChannel.bindStore users;
                            // nothing extra is required here.
                        },
                        asyncEnd(message) {
                            const span = message && message[spanKey];
                            if (span && typeof span.end === "function") span.end();
                        },
                        error(message, error) {
                            const span = message && message[spanKey];
                            if (span && typeof span.recordException === "function") {
                                span.recordException(error);
                                span.end();
                            }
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
            channels: Object.freeze(subscriptions.map((s) => s.name)),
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
    const MAX_LABEL_KEY_BYTES = 64;
    const MAX_LABEL_VALUE_BYTES = 256;
    const DEFAULT_BUCKETS = [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1, 2.5, 5, 7.5, 10];

    const meterProviderBrand = new WeakSet();
    const meterState = makeProviderState(() => new NoopMeterProvider());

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

    class MemoryMeterProvider {
        constructor() {
            this.name = "memory";
            this.samples = [];
            brandMeterProvider(this);
        }

        onRecord(sample) {
            arrayPush(this.samples, sample);
            if (this.samples.length > 10000) arraySplice(this.samples, 0, 1);
        }

        snapshot() {
            return snapshotMetrics();
        }

        clear() {
            this.samples.length = 0;
        }

        flush() {}
        shutdown() {}
    }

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

    class MetricRegistry {
        constructor() {
            this.instruments = new Map();
            this.meters = new Map();
            this.cardinalityOverflow = 0;
            this.instrumentOverflow = 0;
        }
    }
    const defaultRegistry = new MetricRegistry();

    function registryFrom(value) {
        if (!value) return defaultRegistry;
        if (value instanceof MetricRegistry) return value;
        if (value._registry instanceof MetricRegistry) return value._registry;
        if (value.registry instanceof MetricRegistry) return value.registry;
        return defaultRegistry;
    }

    function sanitizeLabelPart(text, maxBytes) {
        const cleaned = stripControl(String(text));
        return truncateUtf8(cleaned, maxBytes).replace(/\.\.\.\[truncated\]$/, "");
    }

    function sanitizeLabels(attrs) {
        const out = create(null);
        if (!attrs || typeof attrs !== "object") return out;
        const keys = objectKeys(attrs).sort();
        let count = 0;
        for (const rawKey of keys) {
            if (count >= MAX_LABELS) break;
            const key = sanitizeLabelPart(rawKey, MAX_LABEL_KEY_BYTES);
            if (key === "" || key === "__proto__") continue;
            count += 1;
            const rawValue = attrs[rawKey];
            out[key] = sanitizeLabelPart(
                rawValue === undefined || rawValue === null ? "" : String(rawValue),
                MAX_LABEL_VALUE_BYTES,
            );
        }
        return out;
    }

    function seriesKeyOf(labels) {
        const keys = objectKeys(labels).sort();
        const parts = [];
        for (const key of keys) arrayPush(parts, `${key}=${labels[key]}`);
        return parts.join("\u0000");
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
        const provider = currentProvider(meterState);
        if (provider && typeof provider.onRecord === "function") {
            try {
                provider.onRecord({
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

    class Instrument {
        constructor(registry, meter, type, name, opts, noop) {
            this._registry = registry;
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
        }

        _resolveSeries(attrs) {
            let labels = sanitizeLabels(attrs);
            let key = seriesKeyOf(labels);
            let series = mapGet(this._series, key);
            if (series) return { labels, entry: series };
            if (this._series.size >= MAX_SERIES) {
                this._registry.cardinalityOverflow += 1;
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
            if (this.type === "counter" || this.type === "upDownCounter") {
                this._recordValue(value === undefined ? 1 : value, attrs);
            } else {
                this._recordValue(value, attrs);
            }
            return this;
        }

        record(value, attrs) {
            this._recordValue(value, attrs);
            return this;
        }

        observe(value, attrs) {
            this._recordValue(value, attrs);
            return this;
        }

        bind(attrs) {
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
        const clean = buckets.filter((b) => nativeIsFinite(b)).sort((a, b) => a - b);
        return clean.length > 0 ? clean : DEFAULT_BUCKETS.slice();
    }

    function obtainInstrument(registry, meter, type, name, opts) {
        if (typeof name !== "string" || name === "") {
            throw typeErr(`${type} requires a non-empty string name`);
        }
        const key = `${meter} ${type} ${name}`;
        let instrument = mapGet(registry.instruments, key);
        if (instrument) return instrument;
        if (registry.instruments.size >= MAX_INSTRUMENTS) {
            registry.instrumentOverflow += 1;
            return new Instrument(registry, meter, type, name, opts, true);
        }
        instrument = new Instrument(registry, meter, type, name, opts, false);
        mapSet(registry.instruments, key, instrument);
        return instrument;
    }

    class Meter {
        constructor(registry, name, opts) {
            this._registry = registry;
            this.name = name;
            this.description = opts && typeof opts.description === "string" ? opts.description : "";
            this.version = opts && typeof opts.version === "string" ? opts.version : undefined;
        }

        counter(name, opts) {
            return obtainInstrument(this._registry, this.name, "counter", name, opts);
        }

        upDownCounter(name, opts) {
            return obtainInstrument(this._registry, this.name, "upDownCounter", name, opts);
        }

        gauge(name, opts) {
            return obtainInstrument(this._registry, this.name, "gauge", name, opts);
        }

        histogram(name, opts) {
            return obtainInstrument(this._registry, this.name, "histogram", name, opts);
        }

        observableGauge(name, callback, opts) {
            const instrument = obtainInstrument(
                this._registry, this.name, "observableGauge", name, opts,
            );
            if (typeof callback === "function") instrument._callback = callback;
            return instrument;
        }
    }

    function createMeter(name, opts) {
        const meterName = typeof name === "string" && name !== "" ? name : "default";
        return new Meter(defaultRegistry, meterName, opts);
    }
    function getMeter(name, opts) {
        const meterName = typeof name === "string" && name !== "" ? name : "default";
        let meter = mapGet(defaultRegistry.meters, meterName);
        if (!meter) {
            meter = new Meter(defaultRegistry, meterName, opts);
            mapSet(defaultRegistry.meters, meterName, meter);
        }
        return meter;
    }

    function setMeterProvider(provider, opts) {
        return setProvider(meterState, provider, opts, validateMeterProvider);
    }
    function getMeterProvider() {
        return currentProvider(meterState);
    }

    function collectObservableSeries(instrument) {
        const collected = new Map();
        if (typeof instrument._callback !== "function") return collected;
        const observer = {
            record(value, attrs) {
                if (!nativeIsFinite(value)) return;
                const labels = sanitizeLabels(attrs);
                mapSet(collected, seriesKeyOf(labels), { labels, value });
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
        const instruments = Array.from(registry.instruments.values()).sort((a, b) => {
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
                cardinality: registry.cardinalityOverflow,
                instruments: registry.instrumentOverflow,
            },
        };
    }

    function escapeLabelValue(value) {
        return String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\n");
    }
    function prometheusLabels(labels, extra) {
        const merged = objectAssign({}, labels);
        if (extra) objectAssign(merged, extra);
        const keys = objectKeys(merged).sort();
        if (keys.length === 0) return "";
        return `{${keys.map((k) => `${k}="${escapeLabelValue(merged[k])}"`).join(",")}}`;
    }
    function formatMetricValue(value) {
        if (value === null || value === undefined) return "0";
        return String(value);
    }

    function renderPrometheus(registryArg) {
        const registry = registryFrom(registryArg);
        const snapshot = instrumentSnapshot(registry);
        let out = "";
        for (const instrument of snapshot) {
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
        if (registry.cardinalityOverflow > 0 || registry.instrumentOverflow > 0) {
            out += "# TYPE vaelx_telemetry_metric_cardinality_overflow_total counter\n";
            out += `vaelx_telemetry_metric_cardinality_overflow_total ${registry.cardinalityOverflow}\n`;
            out += "# TYPE vaelx_telemetry_metric_overflow_instruments_total counter\n";
            out += `vaelx_telemetry_metric_overflow_instruments_total ${registry.instrumentOverflow}\n`;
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
