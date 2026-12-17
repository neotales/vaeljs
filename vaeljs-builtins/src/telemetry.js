function installVaelTelemetry(host, promiseHooks) {
    "use strict";

    // Shared `vael:log`, `vael:trace`, and `vael:metrics` implementation for
    // both engines (V8, QuickJS/Lite, wasm32). One factory evaluation returns
    // all three module objects over a single closure state: one intrinsic
    // async-context carrier, one redactor, and one provider-lock state per
    // signal. Zero engine dependencies and zero I/O of its own; the engine
    // supplies optional host hooks (`print`, `getEnv`, `setPromiseHooks`,
    // `getDiagnosticsChannelModule`, `isStdoutTty`, `hostLocked`).

    if (!host || typeof host !== "object") {
        throw new TypeError("vael telemetry host must be an object");
    }
    const hostPrimordials = host.primordials && typeof host.primordials === "object"
        ? host.primordials
        : null;
    // All intrinsic operations in this lazy factory come from the immutable
    // bootstrap bag when the engine supplies one (both V8 and Lite do). This
    // keeps lazy import, provider dispatch, lifecycle and OTLP helpers working
    // even if guest code replaced mutable prototype/global intrinsics before
    // the first telemetry import.
    const P = hostPrimordials || Object.create(null);
    const NativeError = P.Error || Error;
    const NativeTypeError = P.TypeError || TypeError;
    const NativeRangeError = P.RangeError || RangeError;
    const defineProperty = P.objectDefineProperty || Object.defineProperty;
    const freeze = P.objectFreeze || Object.freeze;
    const create = P.objectCreate || Object.create;
    const objectKeys = P.objectKeys || Object.keys;
    const getOwnPropertyDescriptor = P.objectGetOwnPropertyDescriptor || Object.getOwnPropertyDescriptor;
    const arrayIsArray = P.arrayIsArray || Array.isArray;
    const objectGetOwnPropertySymbols = P.objectGetOwnPropertySymbols || Object.getOwnPropertySymbols;
    const StringCtor = P.String || String;
    function objectAssign(target, ...sources) {
        for (let s = 0; s < sources.length; s += 1) {
            const source = sources[s];
            if (source === null || source === undefined) continue;
            const keys = objectKeys(source);
            for (let i = 0; i < keys.length; i += 1) target[keys[i]] = source[keys[i]];
        }
        return target;
    }
    const hasOwn = P.hasOwn || Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    // Boot-captured promise intrinsics for the QuickJS restore-reaction
    // injection in `__init` below, and for provider/lifecycle continuations.
    // Microtask scheduling goes through the bootstrap carrier, never a
    // factory-time `globalThis.queueMicrotask` capture.
    const bootPromiseThen = P.promiseThen || Function.prototype.call.bind(Promise.prototype.then);
    const PromiseCtor = P.Promise || Promise;
    const promiseResolve = P.promiseResolve || Function.prototype.call.bind(Promise.resolve, Promise);
    const arrayPush = P.arrayPush || Function.prototype.call.bind(Array.prototype.push);
    const arraySlice = P.arraySlice || Function.prototype.call.bind(Array.prototype.slice);
    const arraySplice = P.arraySplice || Function.prototype.call.bind(Array.prototype.splice);
    const arrayFilter = P.arrayFilter || Function.prototype.call.bind(Array.prototype.filter);
    const arrayMap = P.arrayMap || Function.prototype.call.bind(Array.prototype.map);
    const arraySort = P.arraySort || Function.prototype.call.bind(Array.prototype.sort);
    const arrayJoin = P.arrayJoin || Function.prototype.call.bind(Array.prototype.join);
    const arrayIncludes = P.arrayIncludes || Function.prototype.call.bind(Array.prototype.includes);
    const arrayIndexOf = P.arrayIndexOf || Function.prototype.call.bind(Array.prototype.indexOf);
    const arrayFrom = P.arrayFrom || Array.from;
    const arrayReverse = P.arrayReverse || Function.prototype.call.bind(Array.prototype.reverse);
    const mapGet = P.mapGet || Function.prototype.call.bind(Map.prototype.get);
    const mapSet = P.mapSet || Function.prototype.call.bind(Map.prototype.set);
    const mapHas = P.mapHas || Function.prototype.call.bind(Map.prototype.has);
    const mapDelete = P.mapDelete || Function.prototype.call.bind(Map.prototype.delete);
    const mapClear = P.mapClear || Function.prototype.call.bind(Map.prototype.clear);
    const mapForEach = P.mapForEach || Function.prototype.call.bind(Map.prototype.forEach);
    const makeMap = P.Map || Map;
    const setAdd = P.setAdd || Function.prototype.call.bind(Set.prototype.add);
    const setHas = P.setHas || Function.prototype.call.bind(Set.prototype.has);
    const setSize = P.setSizeGet || P.setSize
        || Function.prototype.call.bind(getOwnPropertyDescriptor(Set.prototype, "size").get);
    const setDelete = P.setDelete || Function.prototype.call.bind(Set.prototype.delete);
    const setForEach = P.setForEach || Function.prototype.call.bind(Set.prototype.forEach);
    const makeSet = P.Set || Set;
    function makeStringSet(values) {
        const out = new makeSet();
        for (let i = 0; i < values.length; i += 1) setAdd(out, values[i]);
        return out;
    }
    const makeWeakMap = P.WeakMap || WeakMap;
    const makeWeakSet = P.WeakSet || WeakSet;
    const weakAdd = P.weakSetAdd || Function.prototype.call.bind(WeakSet.prototype.add);
    const weakHas = P.weakSetHas || Function.prototype.call.bind(WeakSet.prototype.has);
    const weakDelete = P.weakSetDelete || Function.prototype.call.bind(WeakSet.prototype.delete);
    const weakMapGet = P.weakMapGet || Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapHas = P.weakMapHas || Function.prototype.call.bind(WeakMap.prototype.has);
    const weakMapSet = P.weakMapSet || Function.prototype.call.bind(WeakMap.prototype.set);
    const weakMapDelete = P.weakMapDelete || Function.prototype.call.bind(WeakMap.prototype.delete);
    const reflectApply = P.reflectApply || Reflect.apply;
    const stringCharCodeAt = P.stringCharCodeAt || Function.prototype.call.bind(String.prototype.charCodeAt);
    const stringSlice = P.stringSlice || Function.prototype.call.bind(String.prototype.slice);
    const stringIndexOf = P.stringIndexOf || Function.prototype.call.bind(String.prototype.indexOf);
    const stringLastIndexOf = P.stringLastIndexOf || Function.prototype.call.bind(String.prototype.lastIndexOf);
    // Pristine native `URL` constructor + `origin` getter captured in
    // the bootstrap primordials bag (never a lazy global read), used by
    // `originOf` so ASCII IDNA/default-port handling matches the Rust
    // `url::Url` parser bit-for-bit. Absent on engines whose bag could
    // not capture them at bootstrap: `originOf` then uses its
    // ASCII-only fail-closed fallback.
    const NativeURLCtor = P.URL && typeof P.URL === "function" ? P.URL : null;
    const nativeUrlOriginGet =
        P.urlOriginGet && typeof P.urlOriginGet === "function" ? P.urlOriginGet : null;
    const stringToLowerCase = P.stringToLowerCase || Function.prototype.call.bind(String.prototype.toLowerCase);
    const stringStartsWith = P.stringStartsWith || Function.prototype.call.bind(String.prototype.startsWith);
    const stringEndsWith = P.stringEndsWith || Function.prototype.call.bind(String.prototype.endsWith);
    const stringIncludes = P.stringIncludes || Function.prototype.call.bind(String.prototype.includes);
    const stringTrim = P.stringTrim || Function.prototype.call.bind(String.prototype.trim);
    const stringSplit = P.stringSplit || Function.prototype.call.bind(String.prototype.split);
    const stringReplace = P.stringReplace || Function.prototype.call.bind(String.prototype.replace);
    const stringPadEnd = P.stringPadEnd || Function.prototype.call.bind(String.prototype.padEnd);
    const stringPadStart = P.stringPadStart || Function.prototype.call.bind(String.prototype.padStart);
    const stringFromCharCode = P.stringFromCharCode || String.fromCharCode;
    const dateParse = P.dateParse || Date.parse;
    const dateToIsoString = P.dateToIsoString || Function.prototype.call.bind(Date.prototype.toISOString);
    const DateCtor = P.Date || Date;
    const nativeStringify = P.jsonStringify || JSON.stringify;
    const nativeParse = P.jsonParse || JSON.parse;
    const nativeIsFinite = P.numberIsFinite || Number.isFinite;
    const nativeIsInteger = P.numberIsInteger || Number.isInteger;
    const mathFloor = P.mathFloor || Math.floor;
    const mathMax = P.mathMax || Math.max;
    const mathMin = P.mathMin || Math.min;
    const dateNow = P.dateNow || Date.now;
    const symbolDispose = P.symbolDispose !== undefined
        ? P.symbolDispose
        : (typeof Symbol.dispose === "symbol" ? Symbol.dispose : null);
    const cryptoObj = typeof globalThis.crypto === "object" && globalThis.crypto !== null
        ? globalThis.crypto
        : null;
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
        const line = stringEndsWith(text, "\n") ? stringSlice(text, 0, -1) : text;
        if (isError) console.error(line);
        else console.log(line);
    }

    // ------------------------------------------------------------------ errors
    class TelemetryError extends NativeError {
        constructor(code, message) {
            const text = typeof message === "string" && message !== ""
                ? message
                : StringCtor(code);
            super(text);
            defineProperty(this, "name", {
                value: "TelemetryError", writable: true, configurable: true, enumerable: false,
            });
            defineProperty(this, "code", {
                value: StringCtor(code), writable: true, configurable: true, enumerable: false,
            });
            if (!stringIncludes(text, this.code)) this.message = `${this.code}: ${text}`;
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
    //     held by the bootstrap promise-hook carrier (passed as `promiseHooks`,
    //     never published on globalThis) so node:async_hooks can compose
    //     instead of clobbering. A guest-planted
    //     `Symbol.for("vael.telemetry.promiseHooks")` is ignored;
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
            return reflectApply(fn, thisArg, args);
        } finally {
            currentCtx = prev;
        }
    }

    let quickjsInject = false;
    const hostHooksInstalledFor = new makeWeakSet();
    // Captured at factory entry. The carrier is frozen and its WeakSet is not
    // reachable from a guest-forged object, so a pre-populated
    // `globalThis[Symbol.for("vael.telemetry.promiseHooks")]` cannot pass
    // `isTrusted`.
    const promiseHooksCarrier = promiseHooks && typeof promiseHooks === "object"
        ? promiseHooks
        : null;
    function trustedRegistry() {
        if (!promiseHooksCarrier
            || typeof promiseHooksCarrier.get !== "function"
            || typeof promiseHooksCarrier.isTrusted !== "function") {
            return null;
        }
        let existing = null;
        try {
            existing = promiseHooksCarrier.get();
        } catch {
            return null;
        }
        if (!existing || promiseHooksCarrier.isTrusted(existing) !== true
            || typeof existing.register !== "function") {
            return null;
        }
        return existing;
    }
    function promiseHookRegistry() {
        const existing = trustedRegistry();
        if (existing) return existing;
        const subs = [];
        const states = new makeWeakMap();
        // Identity of restore/reset callbacks. A WeakSet membership test does
        // not read properties of the function, so guest code cannot forge it
        // with `Symbol.for` or a proxy trap.
        const internalCallbacks = new makeWeakSet();
        let stackTop = null;
        let scopeSeq = 0;
        let activeRestoreDepth = 0;
        let rootPrevs = null;
        let lastRestored = null;
        // Mutable flags stay in this closure. The published registry is frozen,
        // so guest code cannot flip injection or replace `isInternalCallback`.
        let injecting = false;

        function captureSubscriberState() {
            const m = create(null);
            for (let i = 0; i < subs.length; i += 1) {
                try {
                    m[i] = subs[i].capture();
                } catch {
                    m[i] = undefined;
                }
            }
            return m;
        }

        function subscriberStateActive(m) {
            if (!m) return false;
            for (let i = 0; i < subs.length; i += 1) {
                const sub = subs[i];
                let active = m[i] !== undefined;
                if (sub.isActive) {
                    try { active = sub.isActive(m[i]) === true; } catch { active = false; }
                }
                if (active) return true;
            }
            return false;
        }

        function sameCaptured(now, saved) {
            return now === saved
                || (now && saved && typeof now === "object" && typeof saved === "object"
                    && now.context === saved.context);
        }

        const registry = {
            __proto__: null,
            register(capture, restore, isActive) {
                if (typeof capture !== "function" || typeof restore !== "function") return;
                arrayPush(subs, {
                    capture,
                    restore,
                    isActive: typeof isActive === "function" ? isActive : null,
                });
            },
            // Monotonic id of the latest promise observed by `__init`. `als.run`
            // snapshots this before invoking the callback so a promise created
            // during that call can be distinguished from one merely returned.
            currentScopeSeq() {
                return scopeSeq;
            },
            isInternalCallback(fn) {
                try {
                    return weakHas(internalCallbacks, fn) === true;
                } catch {
                    return false;
                }
            },
            // Rebind a promise created inside `als.run`/`als.exit` that is being
            // returned to the caller. Inspects only the type and WeakMap
            // membership of `promise` — no property lookup, no `.then`.
            rebindReturnedPromise(promise, seqStart) {
                if (typeof promise !== "object" || promise === null) return;
                let entry = null;
                try {
                    if (weakMapHas(states, promise) !== true) return;
                    entry = weakMapGet(states, promise);
                } catch {
                    return;
                }
                if (!entry || typeof entry.seq !== "number" || !(entry.seq > seqStart)) return;
                const outer = captureSubscriberState();
                // `restoreReaction` reads `entry.vals` / `entry.cancelled` when
                // the promise fulfills, so this rewrite lands before that.
                entry.vals = outer;
                // Always recompute. An inactive rebind followed by an active
                // rebind of the same promise must clear `cancelled`.
                entry.cancelled = !subscriberStateActive(outer);
            },
            __init(promise) {
                scopeSeq += 1;
                const seq = scopeSeq;
                const vals = captureSubscriberState();
                const entry = create(null);
                entry.vals = vals;
                entry.seq = seq;
                entry.cancelled = false;
                try {
                    weakMapSet(states, promise, entry);
                } catch {
                    return;
                }
                // QuickJS native hooks wrap `then` invocation, not reaction
                // jobs, so a fulfillment-only restore reaction registered at
                // creation (before user reactions) re-enters the captured
                // context for await continuations; a guarded microtask then
                // unwinds it behind already-queued user jobs. No rejection
                // handler is attached to the source promise.
                if (subscriberStateActive(vals) && quickjsInject && !injecting
                    && promise && bootPromiseThen) {
                    injecting = true;
                    try {
                        const restoreReaction = () => {
                            // A cancelled rebind must not apply any snapshot.
                            // Applying one without scheduling `reset` sticks
                            // that store into the caller's continuation.
                            if (entry.cancelled === true) return;
                            const m = entry.vals;
                            const wasZero = activeRestoreDepth === 0;
                            const prevLast = lastRestored;
                            const prevRoot = rootPrevs;
                            let callPrevs = null;
                            if (wasZero) {
                                rootPrevs = create(null);
                                for (let i = 0; i < subs.length; i += 1) {
                                    try { rootPrevs[i] = subs[i].restore(m[i]); } catch { rootPrevs[i] = undefined; }
                                }
                            } else {
                                callPrevs = create(null);
                                for (let i = 0; i < subs.length; i += 1) {
                                    try { callPrevs[i] = subs[i].restore(m[i]); } catch { callPrevs[i] = undefined; }
                                }
                            }
                            lastRestored = m;
                            activeRestoreDepth += 1;
                            // One-shot: a scheduler that both queues `reset` and
                            // throws must not decrement `activeRestoreDepth` twice.
                            let resetDone = false;
                            const reset = () => {
                                if (resetDone) return;
                                resetDone = true;
                                activeRestoreDepth -= 1;
                                if (activeRestoreDepth !== 0) return;
                                const baseline = rootPrevs;
                                const restored = lastRestored;
                                rootPrevs = null;
                                lastRestored = null;
                                if (!baseline || !restored) return;
                                for (let i = subs.length - 1; i >= 0; i -= 1) {
                                    try {
                                        const now = subs[i].capture();
                                        if (sameCaptured(now, restored[i])) subs[i].restore(baseline[i]);
                                    } catch { /* best effort unwind */ }
                                }
                            };
                            // Private identity, not a forgeable well-known symbol.
                            // The bootstrap carrier schedules `reset`. A guest
                            // `queueMicrotask` (including the node:async_hooks
                            // snapshot wrapper) must not run it: wrapping `reset`
                            // would re-apply the store this microtask just cleared.
                            weakAdd(internalCallbacks, reset);
                            // Scheduling must not itself be injected while the
                            // restored context is active, or QuickJS would
                            // recursively schedule restore reactions forever.
                            injecting = true;
                            try {
                                promiseHooksCarrier.scheduleMicrotask(reset);
                            } catch (err) {
                                if (!resetDone) {
                                    resetDone = true;
                                    activeRestoreDepth -= 1;
                                    const rollback = activeRestoreDepth === 0 ? rootPrevs : callPrevs;
                                    if (rollback) {
                                        for (let i = subs.length - 1; i >= 0; i -= 1) {
                                            try { subs[i].restore(rollback[i]); } catch { /* best-effort rollback */ }
                                        }
                                    }
                                    if (activeRestoreDepth === 0) rootPrevs = prevRoot;
                                    lastRestored = prevLast;
                                }
                                throw err;
                            } finally {
                                injecting = false;
                            }
                        };
                        // Mark before `then` so the node:async_hooks snapshot
                        // patch leaves this reaction unwrapped. Wrapping it
                        // would restore the pre-job ALS context in the wrapper's
                        // `finally`, clobbering this injection before queued
                        // user jobs / await resumes run.
                        weakAdd(internalCallbacks, restoreReaction);
                        const derived = bootPromiseThen(promise, restoreReaction);
                        if (derived) bootPromiseThen(derived, undefined, () => {});
                    } catch {
                        // Injection is best-effort context propagation.
                    } finally {
                        injecting = false;
                    }
                }
            },
            __before(promise) {
                let entry = null;
                try {
                    entry = weakMapGet(states, promise);
                } catch {
                    entry = null;
                }
                const m = entry && entry.cancelled !== true ? entry.vals : null;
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
        // `adopt` freezes with the bootstrap `Object.freeze`. Do not pass
        // this registry through the factory-time `freeze` captured above.
        if (promiseHooksCarrier && typeof promiseHooksCarrier.adopt === "function") {
            let adopted = null;
            try {
                adopted = promiseHooksCarrier.adopt(registry);
            } catch {
                adopted = null;
            }
            if (adopted && promiseHooksCarrier.isTrusted(adopted) === true) return adopted;
            if (typeof promiseHooksCarrier.freeze === "function") {
                try {
                    promiseHooksCarrier.freeze(registry);
                } catch {
                    // Best-effort freeze when adopt fails.
                }
            }
        } else if (promiseHooksCarrier && typeof promiseHooksCarrier.freeze === "function") {
            try {
                promiseHooksCarrier.freeze(registry);
            } catch {
                // Best-effort freeze when adopt is unavailable.
            }
        }
        return registry;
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
            return true;
        }
        if (typeof host.setPromiseHooks !== "function") return false;
        try {
            const registry = promiseHookRegistry();
            registry.register(capture, restore, captureIsActive);
            // Engine bootstrap publishes a frozen registry with this flag
            // already true. Registries created here keep the one-shot bit in
            // `hostHooksInstalledFor` so the frozen object has no writable flag.
            if (registry.__vaelHookInstalled !== true && !weakHas(hostHooksInstalledFor, registry)) {
                weakAdd(hostHooksInstalledFor, registry);
                host.setPromiseHooks(
                    (promise) => registry.__init(promise),
                    (promise) => registry.__before(promise),
                    (promise) => registry.__after(promise),
                    null,
                );
            }
            try {
                if (promiseHooksCarrier && typeof promiseHooksCarrier.freeze === "function") {
                    promiseHooksCarrier.freeze(registry);
                }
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
            return reflectApply(origThen, this, [wrap(onFulfilled), wrap(onRejected)]);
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
    const SENSITIVE_KEYS = makeStringSet([
        "password", "passwd", "secret", "token", "api_key", "apikey",
        "authorization", "proxy-authorization", "cookie", "set-cookie",
        "private_key", "client_secret", "x-api-key", "credential",
        "connection_string", "access_token", "refresh_token", "auth_token",
        "session_token", "bearer", "sig", "signature", "x-amz-signature",
        "x-amz-security-token", "api-key",
    ]);
    const ALLOWED_KEYS = makeStringSet([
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
            const code = stringCharCodeAt(text, i);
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
            const code = stringCharCodeAt(text, i);
            if (code < 0x80) {
                bytes += 1;
            } else if (code < 0x800) {
                bytes += 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < text.length ? stringCharCodeAt(text, i + 1) : 0;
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

    const TRUNCATE_SUFFIX = "...[truncated]";
    // Single early-stop pass: scanning stops as soon as the byte budget is
    // exceeded (O(limit) even for multi-megabyte inputs), and the suffix is
    // appended only when truncation actually happened, so a fitting string
    // that literally ends with "...[truncated]" is preserved verbatim.
    function truncateBytes(text, maxBytes, withSuffix) {
        const budget = withSuffix ? mathMax(0, maxBytes - 14) : maxBytes;
        let used = 0;
        let end = 0;
        let cut = 0;
        while (end < text.length) {
            const code = stringCharCodeAt(text, end);
            let width = 1;
            let bytes = 1;
            if (code >= 0x80 && code < 0x800) {
                bytes = 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = end + 1 < text.length ? stringCharCodeAt(text, end + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    width = 2;
                    bytes = 4;
                } else {
                    bytes = 3;
                }
            } else if (code >= 0x800) {
                bytes = 3;
            }
            used += bytes;
            if (used > maxBytes) {
                return withSuffix ? stringSlice(text, 0, cut) + TRUNCATE_SUFFIX : stringSlice(text, 0, cut);
            }
            end += width;
            if (used <= budget) cut = end;
        }
        return text;
    }

    function truncateUtf8(text, maxBytes) {
        return truncateBytes(text, maxBytes, true);
    }

    function truncateBytesNoSuffix(text, maxBytes) {
        return truncateBytes(text, maxBytes, false);
    }

    // UTF-8 byte length capped at `cap`: returns as soon as the cap is exceeded.
    function utf8ByteLengthCapped(text, cap) {
        let bytes = 0;
        for (let i = 0; i < text.length; i += 1) {
            const code = stringCharCodeAt(text, i);
            if (code < 0x80) {
                bytes += 1;
            } else if (code < 0x800) {
                bytes += 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < text.length ? stringCharCodeAt(text, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    i += 1;
                } else {
                    bytes += 3;
                }
            } else {
                bytes += 3;
            }
            if (bytes > cap) return bytes;
        }
        return bytes;
    }

    const QUERY_SENSITIVE = makeStringSet([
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
        // Primordials only: `stringCharCodeAt` / `stringFromCharCode` /
        // `stringToLowerCase` are the bootstrap-captured call-bound
        // intrinsics, so poisoned `String.prototype.charCodeAt`,
        // `String.fromCharCode`, or `String.prototype.toLowerCase`
        // can never change (or crash) sensitive-key decoding.
        let out = "";
        for (let i = 0; i < name.length; i += 1) {
            if (name[i] === "%" && i + 2 < name.length + 1 && i + 2 <= name.length - 1) {
                const hi = hexValue(stringCharCodeAt(name, i + 1));
                const lo = hexValue(stringCharCodeAt(name, i + 2));
                if (hi >= 0 && lo >= 0) {
                    out += stringFromCharCode(hi * 16 + lo);
                    i += 2;
                    continue;
                }
            }
            out += name[i];
        }
        return stringToLowerCase(out);
    }

    function isSchemeChar(code) {
        return (code >= 0x30 && code <= 0x39) || (code >= 0x41 && code <= 0x5a)
            || (code >= 0x61 && code <= 0x7a) || code === 0x2b || code === 0x2d
            || code === 0x2e;
    }

    // Linear-time O(n) URL scrubbing via single non-overlapping scans; no
    // backtracking regex and no rescanning of already-consumed regions.
    function scrubUrlText(text, singleUrl = false) {
        // Pass 1: redact userinfo (user:pass@ and user@) in scheme://authority.
        // The backward scheme probe is bounded to 33 chars in freeform
        // mode (a scheme longer than 32 is invalid anyway) so a `://`
        // after a huge scheme-like run stays O(1). Single-URL mode scans
        // back to offset 0 with no length cap: its input is already
        // bounded to 65,536 chars by `safeSpanUrl`. The authority is
        // scanned once tracking the last `@`.
        const pass1 = [];
        let start = 0;
        while (true) {
            // Single-URL mode: ONLY a leading scheme at offset 0
            // (`^[A-Za-z][A-Za-z0-9+.-]*:`) may open an authority span,
            // and only once. Colons inside the path, query, or fragment
            // (e.g. `?a=foo:bar&token=u@SECRET`) are NEVER schemes:
            // after the single leading authority (if any) Pass 1 ends
            // and Pass 2 query-key scrubbing runs from the first `?`.
            // Freeform mode stays strict on `scheme://` at any offset
            // so log text can never swallow a second URL into the
            // first one's authority scan.
            if (singleUrl === true && start !== 0) {
                arrayPush(pass1, stringSlice(text, start));
                break;
            }
            const idx = singleUrl === true
                ? stringIndexOf(text, ":", start)
                : stringIndexOf(text, "://", start);
            if (idx < 0) {
                arrayPush(pass1, stringSlice(text, start));
                break;
            }
            let schemeStart = idx;
            const schemeFloor = singleUrl === true ? start : mathMax(start, idx - 33);
            while (schemeStart > schemeFloor && isSchemeChar(stringCharCodeAt(text, schemeStart - 1))) {
                schemeStart -= 1;
            }
            const schemeCode = schemeStart < idx ? stringCharCodeAt(text, schemeStart) : 0;
            const schemeOk = schemeStart < idx
                && (singleUrl === true || idx - schemeStart <= 32)
                && ((schemeCode >= 0x41 && schemeCode <= 0x5a)
                    || (schemeCode >= 0x61 && schemeCode <= 0x7a));
            if (singleUrl === true && schemeStart !== 0) {
                // Not a leading scheme at offset 0: no authority scan
                // at all; the remainder goes verbatim to Pass 2.
                arrayPush(pass1, stringSlice(text, start));
                break;
            }
            if (!schemeOk) {
                if (singleUrl === true) {
                    arrayPush(pass1, stringSlice(text, start));
                    break;
                }
                const consumed = idx + 3;
                arrayPush(pass1, stringSlice(text, start, consumed));
                start = consumed;
                continue;
            }
            // Single-URL mode: skip ANY leading `/` or `\` after the
            // scheme colon so alternate authority spellings
            // (`http:user@host/`, `https:\\user@host/`,
            // `https:/\user@host/`, `https:///user@host/`) all open
            // the authority span at the same place. The skipped
            // separators stay verbatim in the output slice.
            let authStart = idx + 1;
            if (singleUrl === true) {
                while (authStart < text.length) {
                    const sc = stringCharCodeAt(text, authStart);
                    if (sc !== 0x2f && sc !== 0x5c) break;
                    authStart += 1;
                }
            } else {
                authStart = idx + 3;
            }
            let authEnd = authStart;
            let at = -1;
            // Single-URL mode (`singleUrl === true`, used by
            // `safeSpanUrl` where the entire input is one URL): the
            // authority scan ends ONLY at `/`, `?`, `#`, or end of
            // string. Whitespace, quotes, and angle brackets inside
            // the authority span are authority content for scrubbing
            // purposes: a native URL parser may reject
            // `https://user pass:secret@host/` outright, but the span
            // built BEFORE that rejection must still never leak the
            // credentials. Terminating at whitespace/quotes (the old
            // behavior) left everything after them unredacted.
            //
            // Freeform mode (default, log/error text): the scan ALSO
            // stops at whitespace (`<= 0x20`), quotes (`"`, `'`,
            // backtick), and `<`, `>`, `(`, `)`, `[`, `]` so a first
            // URL without a path slash (e.g. `https://ok.example`)
            // can never swallow past the separator into a SECOND
            // URL's `://` and skip its userinfo redaction.
            while (authEnd < text.length) {
                const code = stringCharCodeAt(text, authEnd);
                // Single-URL mode also ends the authority at `\`:
                // alternate spellings use backslash as a separator.
                if (code === 0x2f || code === 0x3f || code === 0x23
                    || (singleUrl === true && code === 0x5c)) break;
                if (singleUrl !== true
                    && (code <= 0x20 || code === 0x22 || code === 0x27
                        || code === 0x60 || code === 0x3c || code === 0x3e
                        || code === 0x28 || code === 0x29 || code === 0x5b
                        || code === 0x5d)) break;
                if (code === 0x40) at = authEnd;
                authEnd += 1;
            }
            if (at > authStart) {
                arrayPush(pass1, stringSlice(text, start, authStart) + REDACTED + "@");
                start = at + 1;
            } else {
                arrayPush(pass1, stringSlice(text, start, authEnd));
                start = authEnd;
            }
        }
        const first = arrayJoin(pass1, "");
        // Pass 2: redact sensitive query parameter values (percent-decoded names).
        // Chunked slices keep this linear on engines without rope strings.
        const parts = [];
        let chunkStart = 0;
        let i = 0;
        if (singleUrl === true) {
            // Start Pass 2 at the first `?` before any `#` (never at
            // index 0): an `&` inside the path (e.g.
            // `https://example.com/a&b?token=...`) must not be scanned
            // as a query delimiter, or its name scan would skip the
            // real `?` and miss the sensitive parameter after it. With
            // no such `?` there is no query to scrub.
            const queryStart = stringIndexOf(first, "?", 0);
            const fragmentStart = stringIndexOf(first, "#", 0);
            i = queryStart >= 0 && (fragmentStart < 0 || queryStart < fragmentStart)
                ? queryStart
                : first.length;
        }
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
                    const name = stringSlice(first, i + 1, j);
                    if (name !== "" && setHas(QUERY_SENSITIVE, percentDecodeName(name))) {
                        let v = j + 1;
                        while (v < first.length) {
                            const vc = first[v];
                            // Single-URL mode: the value is the rest of
                            // this query parameter — whitespace and
                            // quotes inside it are value content (e.g.
                            // `?token=secret value&ok=1`,
                            // `?api_key="secret"&ok=1`) and must not
                            // terminate redaction early. Only `&`, `#`,
                            // or end of string end the value.
                            if (singleUrl === true) {
                                if (vc === "&" || vc === "#") break;
                            } else if (vc === "&" || vc === "#" || vc === '"'
                                || vc === "'" || vc === "<" || vc === ">" || vc <= " ") break;
                            v += 1;
                        }
                        arrayPush(parts, stringSlice(first, chunkStart, i + 1 + name.length) + "=" + REDACTED);
                        chunkStart = v;
                        i = v;
                        continue;
                    }
                }
                // Non-overlapping: skip the whole scanned name instead of
                // rescanning it from every offset (quadratic on long names).
                i = j;
                continue;
            }
            i += 1;
        }
        arrayPush(parts, stringSlice(first, chunkStart));
        return arrayJoin(parts, "");
    }

    const secretRedactorBrand = new makeWeakSet();
    const secretRedactorState = new makeWeakMap();
    class SecretRedactor {
        constructor(secrets) {
            weakMapSet(secretRedactorState, this, { secrets: [] });
            weakAdd(secretRedactorBrand, this);
            if (secrets !== undefined) {
                const list = arrayIsArray(secrets) ? secrets : [secrets];
                for (let i = 0; i < list.length; i += 1) this.register(list[i]);
            }
        }

        register(secret) {
            if (!weakHas(secretRedactorBrand, this)) {
                throw typeErr("SecretRedactor method requires a SecretRedactor receiver");
            }
            if (typeof secret !== "string" || secret === "") return this;
            const held = weakMapGet(secretRedactorState, this).secrets;
            if (!arrayIncludes(held, secret)) {
                arrayPush(held, secret);
                arraySort(held, (a, b) => b.length - a.length);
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
            const secrets = weakMapGet(secretRedactorState, this).secrets;
            for (let i = 0; i < secrets.length; i += 1) {
                const secret = secrets[i];
                if (stringIncludes(out, secret)) {
                    out = arrayJoin(stringSplit(out, secret), REDACTED);
                }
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
        const lower = stringToLowerCase(StringCtor(key));
        if (setHas(ALLOWED_KEYS, lower)) return false;
        return setHas(SENSITIVE_KEYS, lower);
    }

    const getOwnDesc = getOwnPropertyDescriptor;
    function ownDataValue(obj, key) {
        let desc = null;
        try {
            desc = getOwnDesc(obj, key);
        } catch {
            return { omit: true, value: undefined };
        }
        if (!desc || !hasOwn(desc, "value")) return { omit: true, value: undefined };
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
        if (typeof value === "function" || typeof value === "symbol") return "[TRUNCATED]";
        if (value === null || typeof value !== "object") return value;
        if (depth >= 5) return "[TRUNCATED]";
        if (arrayIsArray(value)) {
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
            if (key === "toJSON") continue;
            if (usedKeys.length >= MAX_ATTRS) {
                truncated = true;
                break;
            }
            const entry = ownDataValue(source, key);
            if (entry.omit) continue;
            if (typeof entry.value === "function" || typeof entry.value === "symbol") continue;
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
        let out = truncateUtf8(typeof message === "string" ? message : StringCtor(message), MAX_MESSAGE_BYTES);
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
            const rank = LEVEL_RANKS[stringToLowerCase(level)];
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
        const parts = stringSplit(raw, ",");
        for (let i = 0; i < parts.length; i += 1) {
            const token = stringTrim(parts[i]);
            if (token && !stringIncludes(token, "=")) {
                const rank = LEVEL_RANKS[stringToLowerCase(token)];
                if (rank !== undefined) return rank;
            }
        }
        return fallback;
    }

    // ------------------------------------------------------------ provider core
    // Private WeakMaps for OTLP sampler branding and meter-reader attach/detach
    // bookkeeping. They live only in this closure; public provider objects carry
    // no properties and cannot forge membership.
    const providerSamplers = new makeWeakMap();
    const meterReaders = new makeWeakMap();
    let otelTransactionBusy = false;
    // Dispatch functions and policy state live only in closure-private slots
    // captured at registration time. Guest code never receives a mutable
    // handle to them: when locked, getters return a frozen facade whose
    // methods delegate to the captured dispatch but cannot be replaced.
    function makeProviderState(defaultFactory, kind) {
        return create(null, {
            provider: { value: null, writable: true, enumerable: true, configurable: true },
            dispatch: { value: null, writable: true, enumerable: true, configurable: true },
            locked: { value: hostLockedInitially, writable: true, enumerable: true, configurable: true },
            veto: { value: null, writable: true, enumerable: true, configurable: true },
            defaultFactory: { value: defaultFactory, writable: true, enumerable: true, configurable: true },
            kind: { value: kind, writable: true, enumerable: true, configurable: true },
            busy: { value: false, writable: true, enumerable: true, configurable: true },
            facade: { value: null, writable: true, enumerable: true, configurable: true },
        });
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
                emit: (record) => reflectApply(emitFn, provider, [record]),
                flush: flushFn ? () => reflectApply(flushFn, provider, []) : undefined,
                shutdown: shutdownFn ? () => reflectApply(shutdownFn, provider, []) : undefined,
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
                onStart: onStartFn ? (r) => reflectApply(onStartFn, provider, [r]) : undefined,
                onEnd: onEndFn ? (r) => reflectApply(onEndFn, provider, [r]) : undefined,
                flush: flushFn ? () => reflectApply(flushFn, provider, []) : undefined,
                shutdown: shutdownFn ? () => reflectApply(shutdownFn, provider, []) : undefined,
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
            onRecord: onRecordFn ? (sample) => reflectApply(onRecordFn, provider, [sample]) : undefined,
            snapshot: snapshotFn ? () => reflectApply(snapshotFn, provider, []) : undefined,
            flush: flushFn ? () => reflectApply(flushFn, provider, []) : undefined,
            shutdown: shutdownFn ? () => reflectApply(shutdownFn, provider, []) : undefined,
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
            // Read every fallible options property BEFORE committing the
            // replacement: a throwing veto/lock getter must leave the
            // previously installed provider untouched.
            const vetoEntry = ownDataValue(options, "veto");
            const lockEntry = ownDataValue(options, "lock");
            const nextVeto = !vetoEntry.omit && typeof vetoEntry.value === "function"
                ? vetoEntry.value
                : null;
            const lockNext = !lockEntry.omit && lockEntry.value === true;
            const veto = state.veto;
            const current = currentProvider(state);
            if (veto && veto(provider, current) === false) throw vetoedError();
            validate(provider);
            const newReader = state.kind === "meter" ? weakMapGet(meterReaders, provider) : undefined;
            if (newReader && typeof newReader.start === "function") newReader.start();
            const oldReader = state.kind === "meter" && state.provider !== provider
                ? weakMapGet(meterReaders, state.provider)
                : undefined;
            const dispatch = captureDispatch(state.kind, provider);
            state.provider = provider;
            state.dispatch = dispatch;
            state.facade = null;
            if (nextVeto) state.veto = nextVeto;
            if (lockNext) {
                state.locked = true;
                try { freeze(provider); } catch { /* best effort */ }
            }
            if (oldReader && oldReader !== newReader && typeof oldReader.stop === "function") {
                try { oldReader.stop(); } catch { /* best effort */ }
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
            const oldReader = state.kind === "meter"
                ? weakMapGet(meterReaders, state.provider)
                : undefined;
            const dispatch = captureDispatch(state.kind, next);
            state.provider = next;
            state.dispatch = dispatch;
            state.veto = null;
            state.facade = null;
            if (oldReader && typeof oldReader.stop === "function") {
                try { oldReader.stop(); } catch { /* best effort */ }
            }
            return next;
        } finally {
            state.busy = false;
        }
    }

    // ---------------------------------------------------------------- vael:log
    const logProviderBrand = new makeWeakSet();
    const loggerBrand = new makeWeakSet();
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
        if (!spec || typeof spec !== "object") {
            throw typeErr("defineLogProvider requires { emit(record) }");
        }
        // Capture every callback/field NOW into private locals; later
        // mutation of the spec object cannot redirect dispatch.
        const emitEntry = ownDataValue(spec, "emit");
        if (emitEntry.omit || typeof emitEntry.value !== "function") {
            throw typeErr("defineLogProvider requires { emit(record) }");
        }
        const nameEntry = ownDataValue(spec, "name");
        const levelEntry = ownDataValue(spec, "level");
        const flushEntry = ownDataValue(spec, "flush");
        const shutdownEntry = ownDataValue(spec, "shutdown");
        const emitFn = emitEntry.value;
        const flushFn = !flushEntry.omit && typeof flushEntry.value === "function" ? flushEntry.value : null;
        const shutdownFn = !shutdownEntry.omit && typeof shutdownEntry.value === "function" ? shutdownEntry.value : null;
        const provider = {
            name: !nameEntry.omit && typeof nameEntry.value === "string" ? nameEntry.value : "custom-log-provider",
            level: levelEntry.omit ? undefined : levelEntry.value,
            emit: (record) => emitFn(record),
            flush: flushFn ? () => flushFn() : undefined,
            shutdown: shutdownFn ? () => shutdownFn() : undefined,
        };
        return brandLogProvider(provider);
    }

    function formatPretty(record) {
        const badge = stringPadEnd(record.level.toUpperCase(), 5, " ");
        let correlation = "";
        if (record.trace_id && record.span_id) {
            correlation = ` [${stringSlice(record.trace_id, 0, 8)}..${stringSlice(record.span_id, 0, 8)}]`;
        }
        let line = `${record.timestamp} ${badge}${correlation} ${stripControl(record.message)}`;
        const fields = record.fields || {};
        for (const key of objectKeys(fields)) {
            const value = fields[key];
            const rendered = typeof value === "string"
                ? stripControl(value)
                : stripControl(typeof value === "object" && value !== null
                    ? (nativeStringify(value) || StringCtor(value))
                    : StringCtor(value));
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
            if (arrayIsArray(options.secrets)) {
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
            return text ? utf8ByteLengthCapped(text, MAX_MEMORY_BYTES) : 64;
        } catch {
            return 1024;
        }
    }
    // Detached, deep-frozen, data-only copy: own data descriptors only, no
    // functions/toJSON/accessors, so retained snapshots can neither mutate
    // provider state nor execute guest serializers later.
    function detachFrozen(value, depth, seen) {
        if (value === null || typeof value !== "object") {
            return (typeof value === "function" || typeof value === "symbol")
                ? "[TRUNCATED]"
                : value;
        }
        if (depth >= 8 || setHas(seen, value)) return "[TRUNCATED]";
        setAdd(seen, value);
        try {
            if (arrayIsArray(value)) {
                const out = [];
                const limit = mathMin(value.length, 64);
                for (let i = 0; i < limit; i += 1) {
                    const entry = ownDataValue(value, i);
                    arrayPush(out, entry.omit ? "[TRUNCATED]" : detachFrozen(entry.value, depth + 1, seen));
                }
                return freeze(out);
            }
            const out = create(null);
            let count = 0;
            const keys = objectKeys(value);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                if (key === "__proto__" || key === "prototype" || key === "constructor" || key === "toJSON") continue;
                if (count >= MAX_ATTRS) break;
                const entry = ownDataValue(value, key);
                if (entry.omit) continue;
                count += 1;
                out[key] = detachFrozen(entry.value, depth + 1, seen);
            }
            return freeze(out);
        } finally {
            setDelete(seen, value);
        }
    }
    function detachedSnapshot(value) {
        return detachFrozen(value, 0, new makeSet());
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
    const memoryLogBacking = new makeWeakMap();
    class MemoryProvider {
        constructor(opts) {
            const options = opts && typeof opts === "object" ? opts : {};
            this.name = "memory";
            this.level = options.level !== undefined ? options.level : "trace";
            this._redactor = options.redactor && typeof options.redactor.redact === "function"
                ? options.redactor
                : null;
            if (arrayIsArray(options.secrets)) {
                if (!this._redactor) this._redactor = new SecretRedactor();
                for (const secret of options.secrets) this._redactor.register(secret);
            }
            weakMapSet(memoryLogBacking, this, { items: [], bytes: 0 });
            brandLogProvider(this);
        }

        get records() {
            const backing = weakMapGet(memoryLogBacking, this);
            return backing ? freeze(arraySlice(backing.items)) : freeze([]);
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
            pushBounded(backing, detachedSnapshot(rec));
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

    const loggerStateMap = new makeWeakMap();
    function loggerStateOf(logger) {
        return weakMapGet(loggerStateMap, logger);
    }
    function loggerDispatch(st) {
        return st.dispatch || currentDispatch(logState);
    }
    class Logger {
        constructor(name, bindings, provider, level, redactor) {
            weakMapSet(loggerStateMap, this, {
                name: cleanMessage(typeof name === "string" && name !== "" ? name : "vael", defaultRedactor),
                bindings: bindings || create(null),
                provider: provider || null,
                dispatch: provider ? captureDispatch("log", provider) : null,
                level,
                redactor: redactor && typeof redactor.redact === "function" ? redactor : null,
            });
            weakAdd(loggerBrand, this);
        }

        get name() {
            const st = loggerStateOf(this);
            return st ? st.name : "vael";
        }

        _enabledRank(rank) {
            const st = loggerStateOf(this);
            const own = levelRank(st.level, LEVEL_RANKS.trace);
            const provided = levelRank(loggerDispatch(st).level, LEVEL_RANKS.trace);
            return rank >= own && rank >= provided;
        }

        isLevelEnabled(level) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            const rank = levelRank(level, NaN);
            if (rank !== rank) throw typeErr(`unknown log level: ${StringCtor(level)}`);
            return this._enabledRank(rank);
        }

        child(bindings) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            const st = loggerStateOf(this);
            const merged = create(null);
            copyOwnData(merged, st.bindings);
            if (bindings && typeof bindings === "object") copyOwnData(merged, bindings);
            return new Logger(st.name, merged, st.provider, st.level, st.redactor);
        }

        _emit(rank, msgOrThunk, fieldsArg) {
            if (!weakHas(loggerBrand, this)) throw typeErr("Logger method requires a Logger receiver");
            if (!this._enabledRank(rank)) return;
            let message = msgOrThunk;
            let callFields = fieldsArg;
            if (typeof msgOrThunk === "function") {
                const produced = msgOrThunk();
                if (arrayIsArray(produced)) {
                    message = produced[0];
                    if (callFields === undefined) callFields = produced[1];
                } else {
                    message = produced;
                }
            }
            const st = loggerStateOf(this);
            const merged = create(null);
            for (const key of objectKeys(st.bindings)) {
                const entry = ownDataValue(st.bindings, key);
                if (entry.omit) continue;
                const binding = entry.value;
                const value = typeof binding === "function" ? binding() : binding;
                if (value !== undefined) merged[key] = value;
            }
            if (callFields && typeof callFields === "object") copyOwnData(merged, callFields);
            const redactor = st.redactor || defaultRedactor;
            const store = carrierGet();
            const record = {
                timestamp: dateToIsoString(new DateCtor(dateNow())),
                level: levelName(rank),
                target: st.name,
                logger: st.name,
                message: cleanMessage(message === undefined ? "" : message, redactor),
                fields: boundedFields(merged, redactor),
            };
            const spanCtx = store && store.__vaelTelemetrySpan === true ? store.context : null;
            if (spanCtx) {
                record.trace_id = spanCtx.traceId;
                record.span_id = spanCtx.spanId;
                record.trace_flags = spanCtx.traceFlags;
            }
            const dispatch = loggerDispatch(st);
            const enabledNow = levelRank(st.level, LEVEL_RANKS.trace) <= rank
                && levelRank(dispatch.level, LEVEL_RANKS.trace) <= rank;
            if (!enabledNow) return;
            try {
                dispatch.emit(record);
            } finally {
                if (!st.dispatch) emitToHost(record.level, record.target, record.message);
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
    const tracerProviderBrand = new makeWeakSet();
    const spanBrand = new makeWeakSet();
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
        if (!spec || typeof spec !== "object") {
            throw typeErr("defineTracerProvider requires { onStart?(record), onEnd(record) }");
        }
        const onStartEntry = ownDataValue(spec, "onStart");
        const onEndEntry = ownDataValue(spec, "onEnd");
        const onStartFn = !onStartEntry.omit && typeof onStartEntry.value === "function" ? onStartEntry.value : null;
        const onEndFn = !onEndEntry.omit && typeof onEndEntry.value === "function" ? onEndEntry.value : null;
        if (!onStartFn && !onEndFn) {
            throw typeErr("defineTracerProvider requires { onStart?(record), onEnd(record) }");
        }
        const nameEntry = ownDataValue(spec, "name");
        const flushEntry = ownDataValue(spec, "flush");
        const shutdownEntry = ownDataValue(spec, "shutdown");
        const flushFn = !flushEntry.omit && typeof flushEntry.value === "function" ? flushEntry.value : null;
        const shutdownFn = !shutdownEntry.omit && typeof shutdownEntry.value === "function" ? shutdownEntry.value : null;
        return brandTracerProvider({
            name: !nameEntry.omit && typeof nameEntry.value === "string" ? nameEntry.value : "custom-tracer-provider",
            onStart: onStartFn ? (r) => onStartFn(r) : undefined,
            onEnd: onEndFn ? (r) => onEndFn(r) : undefined,
            flush: flushFn ? () => flushFn() : undefined,
            shutdown: shutdownFn ? () => shutdownFn() : undefined,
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

    const memoryTracerBacking = new makeWeakMap();
    class MemoryTracerProvider {
        constructor() {
            this.name = "memory";
            weakMapSet(memoryTracerBacking, this, { items: [], bytes: 0 });
            brandTracerProvider(this);
        }

        get spans() {
            const backing = weakMapGet(memoryTracerBacking, this);
            return backing ? freeze(arraySlice(backing.items)) : freeze([]);
        }

        onStart() {}

        onEnd(record) {
            if (!weakHas(tracerProviderBrand, this)) {
                throw typeErr("MemoryTracerProvider.onEnd requires a MemoryTracerProvider receiver");
            }
            const backing = weakMapGet(memoryTracerBacking, this);
            if (backing) pushBounded(backing, detachedSnapshot(record));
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
                timestamp: dateToIsoString(new DateCtor(dateNow())),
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
        const text = stringReplace(header, /^[ \t]+|[ \t]+$/g, "");
        if (text.length !== 55) return null;
        if (hasControlChars(text)) return null;
        const parts = stringSplit(text, "-");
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
        if (stringIncludes(value, "=")) return false;
        // W3C value grammar permits a leading 0x20; trailing OWS is not part
        // of the value (list parsing trims it around commas).
        if (stringEndsWith(value, " ") || stringEndsWith(value, "\t")) return false;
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
        if (utf8ByteLengthCapped(header, 512) > 512) return null;
        for (let i = 0; i < header.length; i += 1) {
            const c = header.charCodeAt(i);
            if (c === 0x7f || (c < 0x20 && c !== 0x09)) return null;
            if (c > 0x7e) return null;
        }
        const rawPairs = stringSplit(header, ",");
        const out = create(null);
        let members = 0;
        for (const rawPair of rawPairs) {
            const pair = stringReplace(rawPair, /^[ \t]+|[ \t]+$/g, "");
            if (pair === "") continue;
            members += 1;
            if (members > 32) return null;
            const eq = pair.indexOf("=");
            if (eq <= 0) return null;
            const key = stringSlice(pair, 0, eq);
            const value = stringSlice(pair, eq + 1);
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
        if (typeof input !== "object" || arrayIsArray(input)) return null;
        const keys = objectKeys(input);
        if (keys.length > 32) return null;
        const out = create(null);
        let total = 0;
        for (const key of keys) {
            if (!isValidTracestateKey(key)) return null;
            const entry = ownDataValue(input, key);
            if (entry.omit || !isValidTracestateValue(entry.value)) return null;
            if (hasOwn(out, key)) return null;
            // Exact serialized size: members joined by single commas (no
            // trailing comma), so a 512-byte state is valid, not 511.
            total += key.length + 1 + entry.value.length + (total > 0 ? 1 : 0);
            if (total > 512) return null;
            out[key] = entry.value;
        }
        return keys.length === 0 ? undefined : freeze(out);
    }
    function serializeTracestate(state) {
        if (!state) return "";
        const keys = objectKeys(state);
        const pairs = [];
        for (let i = 0; i < keys.length; i += 1) arrayPush(pairs, `${keys[i]}=${state[keys[i]]}`);
        return arrayJoin(pairs, ",");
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
        return `00-${traceId}-${spanId}-${stringPadStart(traceFlags.toString(16), 2, "0")}`;
    }

    function headerGet(headers, name) {
        if (!headers) return undefined;
        if (typeof headers.get === "function") {
            try {
                const value = headers.get(name);
                return value === null || value === undefined ? undefined : StringCtor(value);
            } catch {
                return undefined;
            }
        }
        if (arrayIsArray(headers)) {
            for (const entry of headers) {
                if (arrayIsArray(entry) && stringToLowerCase(StringCtor(entry[0])) === name) {
                    return entry[1] === undefined ? undefined : StringCtor(entry[1]);
                }
            }
            return undefined;
        }
        if (typeof headers === "object") {
            for (const key of objectKeys(headers)) {
                if (stringToLowerCase(key) === name) {
                    const value = headers[key];
                    return value === undefined ? undefined : StringCtor(value);
                }
            }
        }
        return undefined;
    }
    // All values for `name` in encounter order (repeated fields combined).
    function headerGetAll(headers, name) {
        if (!headers) return [];
        if (typeof headers.get === "function") {
            try {
                const value = headers.get(name);
                if (value === null || value === undefined) return [];
                return [StringCtor(value)];
            } catch {
                return [];
            }
        }
        const out = [];
        if (arrayIsArray(headers)) {
            for (const entry of headers) {
                if (arrayIsArray(entry) && stringToLowerCase(StringCtor(entry[0])) === name) {
                    arrayPush(out, entry[1] === undefined ? "" : StringCtor(entry[1]));
                }
            }
            return out;
        }
        if (typeof headers === "object") {
            for (const key of objectKeys(headers)) {
                if (stringToLowerCase(key) === name) {
                    const entry = ownDataValue(headers, key);
                    if (!entry.omit && entry.value !== undefined) arrayPush(out, StringCtor(entry.value));
                }
            }
        }
        return out;
    }
    // Remove every existing field matching `name` case-insensitively.
    function headerDeleteAll(headers, name) {
        if (!headers || typeof headers !== "object") return;
        if (typeof headers.delete === "function") {
            try {
                headers.delete(name);
                return;
            } catch {
                // fall through to structural removal
            }
        }
        if (arrayIsArray(headers)) {
            for (let i = headers.length - 1; i >= 0; i -= 1) {
                const entry = headers[i];
                if (arrayIsArray(entry) && stringToLowerCase(StringCtor(entry[0])) === name) {
                    arraySplice(headers, i, 1);
                }
            }
            return;
        }
        for (const key of objectKeys(headers)) {
            if (stringToLowerCase(key) === name) {
                try { delete headers[key]; } catch { /* frozen carrier */ }
            }
        }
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
        if (arrayIsArray(headers)) {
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
        const tracestateParts = headerGetAll(headers, "tracestate");
        const tracestate = tracestateParts.length === 0
            ? undefined
            : parseTracestate(arrayJoin(tracestateParts, ","));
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
        const state = normalizeTracestate(context.tracestate);
        const serialized = state ? serializeTracestate(state) : "";
        // Replace, never append alongside: drop differently-cased or repeated
        // existing fields first, then write the canonical lowercase names.
        headerDeleteAll(target, "traceparent");
        headerDeleteAll(target, "tracestate");
        headerSet(target, "traceparent", formatted);
        if (serialized) headerSet(target, "tracestate", serialized);
        return target;
    }

    function normalizeStatus(status) {
        if (status === undefined || status === null) return { code: "unset", message: undefined };
        if (typeof status === "string") return { code: status, message: undefined };
        if (typeof status === "number") {
            const code = status === 2 ? "error" : status === 1 ? "ok" : "unset";
            return { code, message: undefined };
        }
        if (typeof status === "object" && !arrayIsArray(status)) {
            const codeEntry = ownDataValue(status, "code");
            let code = codeEntry.omit ? undefined : codeEntry.value;
            if (typeof code === "number") code = code === 2 ? "error" : code === 1 ? "ok" : "unset";
            if (typeof code !== "string" || code === "") code = "unset";
            const messageEntry = ownDataValue(status, "message");
            return {
                code,
                message: !messageEntry.omit && typeof messageEntry.value === "string"
                    ? cleanMessage(messageEntry.value, defaultRedactor)
                    : undefined,
            };
        }
        return { code: "unset", message: undefined };
    }

    const spanStateMap = new makeWeakMap();
    function spanRecordOf(span) {
        return weakMapGet(spanStateMap, span);
    }
    class Span {
        constructor(record) {
            weakMapSet(spanStateMap, this, record);
            weakAdd(spanBrand, this);
        }

        context() {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            const r = spanRecordOf(this);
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
            if (spanRecordOf(this).ended) return this;
            if (typeof key !== "string" || key === "") return this;
            const attrs = spanRecordOf(this).attributes;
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
                for (const key of objectKeys(attributes)) {
                    const entry = ownDataValue(attributes, key);
                    if (!entry.omit) this.setAttribute(key, entry.value);
                }
            }
            return this;
        }

        addEvent(name, attributes) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (spanRecordOf(this).ended) return this;
            if (spanRecordOf(this).events.length >= 64) return this;
            arrayPush(spanRecordOf(this).events, {
                name: cleanMessage(StringCtor(name), defaultRedactor),
                timestamp: dateToIsoString(new DateCtor(dateNow())),
                attributes: attributes ? boundedFields(attributes, defaultRedactor) : create(null),
            });
            return this;
        }

        setStatus(status) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (spanRecordOf(this).ended) return this;
            spanRecordOf(this).status = normalizeStatus(status);
            return this;
        }

        recordException(error) {
            if (!weakHas(spanBrand, this)) throw typeErr("Span method requires a Span receiver");
            if (spanRecordOf(this).ended) return this;
            let message;
            let type;
            if (error && typeof error === "object") {
                message = typeof error.message === "string" ? error.message : StringCtor(error);
                type = typeof error.name === "string" ? error.name : "Error";
            } else {
                message = StringCtor(error);
                type = "Error";
            }
            this.addEvent("exception", {
                "exception.message": cleanMessage(message, defaultRedactor),
                "exception.type": stripControl(type),
            });
            spanRecordOf(this).status = { code: "error", message: cleanMessage(message, defaultRedactor) };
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
            const record = spanRecordOf(this);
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
                attributes: detachedSnapshot(record.attributes),
                events: freeze(record.events.map((e) => freeze({
                    __proto__: null,
                    name: e.name,
                    timestamp: e.timestamp,
                    attributes: detachedSnapshot(e.attributes),
                }))),
                startTime: record.startTime,
                endTime: dateToIsoString(new DateCtor(now)),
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

    function samplerDecision(binding, traceId, isRoot) {
        if (!binding || !binding.sampler) return null;
        const mode = binding.sampler;
        if (mode === "always_on") return true;
        if (mode === "always_off") return false;
        if (mode === "traceidratio") return ratioSample(binding.threshold, traceId);
        if (mode === "parentbased_always_on") return isRoot ? true : null;
        if (mode === "parentbased_always_off") return isRoot ? false : null;
        if (mode === "parentbased_traceidratio") {
            return isRoot ? ratioSample(binding.threshold, traceId) : null;
        }
        return null;
    }
    function ratioSample(threshold, traceId) {
        if (!threshold || threshold === "0") return false;
        const Big = typeof BigInt === "function" ? BigInt : null;
        if (!Big) return false;
        const thresholdValue = Big(threshold);
        const limit = Big("9223372036854775808");
        if (thresholdValue >= limit) return true;
        if (thresholdValue <= Big("0")) return false;
        const low = Big("0x" + traceId.slice(16)) & (limit - Big("1"));
        return low < thresholdValue;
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
        const traceProvider = currentProvider(traceState);
        const samplerBinding = weakMapGet(providerSamplers, traceProvider);
        if (samplerBinding && samplerBinding.active !== false) {
            const isRoot = !parent;
            if (!(isRoot && options.sampled === false)) {
                const decision = samplerDecision(samplerBinding, traceId, isRoot);
                if (decision === true) traceFlags = (traceFlags | 1) & 0xff;
                else if (decision === false) traceFlags = traceFlags & ~1;
            }
        }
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
            startTime: dateToIsoString(new DateCtor(dateNow())),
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
            return bootPromiseThen(
                promiseResolve(result),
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
    // Captured-`Set`-backed allowlist: membership goes through the
    // bootstrap `setHas`/`setAdd`, never an array index loop whose
    // backing store guest code could reach (extra elements, holes
    // from a poisoned index setter, or a replaced `push`).
    let autoPropagateTo = new makeSet();
    let autoChannels = ["vael:fetch", "vael:http", "vael:db", "vael:exec"];
    let autoWanted = false;
    let autoDcSubscribed = false;
    const autoSubscriptions = [];
    const autoMetricDone = new makeWeakSet();
    const autoFinished = new makeWeakSet();
    // Private bootstrap-wired slot shared (by host construction only) with
    // the `vael:fetch` factory. It is never installed on globalThis and no
    // writable global is consulted: fetch reads `handler` from this exact
    // object, and telemetry writes it here when instrumentation is enabled.
    const fetchSlot = host.fetchInstrumentation && typeof host.fetchInstrumentation === "object"
        ? host.fetchInstrumentation
        : null;

    // ASCII-only lowercasing (`A-Z` -> `a-z`) built from captured
    // intrinsics. `String.prototype.toLowerCase` folds non-ASCII
    // characters (e.g. U+0130, U+212A KELVIN SIGN) differently from
    // IDNA/URL host processing, so it must never decide an origin.
    function asciiLowerCase(text) {
        let out = "";
        for (let i = 0; i < text.length; i += 1) {
            const code = stringCharCodeAt(text, i);
            out += code >= 65 && code <= 90
                ? stringFromCharCode(code + 32)
                : stringSlice(text, i, i + 1);
        }
        return out;
    }

    function originOf(url) {
        if (typeof url !== "string") return "";
        // Pre-scan cap (`MAX_URL_BYTES` in the native fetch layer):
        // an oversized input is rejected by native validation anyway,
        // so return "" before ANY scanning, slicing, or parsing work
        // or allocation is spent on it here.
        if (url.length > 65536) return "";
        // WHATWG URL preprocessing (the native `url::Url` parser the
        // fetch layer connects with): strip leading/trailing C0
        // controls and space, then REMOVE every ASCII tab, LF and CR
        // anywhere in the input before parsing. A naive authority
        // scan misreads e.g. `https://allowed.example<TAB>@evil.example/`
        // as the allowlisted host (authority text ends at the tab)
        // while the native parser deletes the tab and connects to
        // `evil.example` (userinfo `allowed.example`) — leaking
        // traceparent/tracestate there. Fail closed instead: any
        // tab/CR/LF inside the trimmed input yields NO origin, so
        // such URLs never receive propagated headers in either
        // direction (`evil<TAB>@allowed` included).
        // Every string operation below goes through bootstrap-captured
        // intrinsics (`stringCharCodeAt`, `stringSlice`, ...), never a
        // prototype method on the value itself, so guest tampering
        // with `String.prototype` can never spoof this security
        // decision (e.g. a poisoned `slice` returning an allowlisted
        // authority for a denied URL).
        let inputStart = 0;
        let inputEnd = url.length;
        while (inputStart < inputEnd && stringCharCodeAt(url, inputStart) <= 0x20) inputStart += 1;
        while (inputEnd > inputStart && stringCharCodeAt(url, inputEnd - 1) <= 0x20) inputEnd -= 1;
        for (let i = inputStart; i < inputEnd; i += 1) {
            const code = stringCharCodeAt(url, i);
            if (code === 0x09 || code === 0x0a || code === 0x0d) return "";
        }
        const input = inputStart === 0 && inputEnd === url.length
            ? url
            : stringSlice(url, inputStart, inputEnd);
        const schemeEnd = stringIndexOf(input, "://");
        if (schemeEnd < 0) return "";
        const scheme = asciiLowerCase(stringSlice(input, 0, schemeEnd));
        if (scheme === "") return "";
        // Scheme must be a valid WHATWG scheme (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`).
        for (let i = 0; i < scheme.length; i += 1) {
            const code = stringCharCodeAt(scheme, i);
            const isAlpha = (code >= 97 && code <= 122);
            const isDigit = code >= 48 && code <= 57;
            const isSchemeTail = code === 43 || code === 45 || code === 46;
            if (!isAlpha && !(i > 0 && (isDigit || isSchemeTail))) return "";
        }
        // WHATWG "special" schemes (http/https/ws/wss/ftp/file) treat
        // `\` as an authority/path delimiter exactly like `/`, matching
        // the native `url::Url` parser the fetch layer connects with.
        // Without this, `https://evil.example\@allowed.example/` would
        // be misread as allowlisted `https://allowed.example` (the `@`
        // strip below) while the native parser connects to
        // `evil.example` — leaking traceparent/tracestate there.
        const isSpecial = scheme === "http" || scheme === "https"
            || scheme === "ws" || scheme === "wss"
            || scheme === "ftp" || scheme === "file";
        const authStart = schemeEnd + 3;
        let authEnd = authStart;
        let authorityHadControl = false;
        while (authEnd < input.length) {
            const code = stringCharCodeAt(input, authEnd);
            if (code === 47 || code === 63 || code === 35) break;
            if (code <= 0x20) {
                // Interior ASCII control/space: NOT an authority
                // terminator. The fallback scanner below must fail
                // closed rather than deriving an origin from the
                // text before the control (the native parser may
                // attribute the URL to a different authority).
                authorityHadControl = true;
                break;
            }
            if (isSpecial && code === 92) break;
            authEnd += 1;
        }
        let authority = stringSlice(input, authStart, authEnd);
        // Userinfo ends at the LAST `@` strictly inside this authority.
        const at = stringLastIndexOf(authority, "@");
        if (at >= 0) authority = stringSlice(authority, at + 1);
        // Fail closed on any non-ASCII host character BEFORE either
        // path below: without a pristine IDNA parser a non-ASCII host
        // (e.g. U+212A KELVIN SIGN, which Unicode-lowercases to `k`)
        // must never collide with an ASCII allowlist entry, because
        // IDNA mapping/punycode results cannot be reproduced by
        // ASCII-only lowercasing. (The native path is therefore only
        // taken for pure-ASCII authorities, where its origin matches
        // the Rust `url::Url` parser bit-for-bit.)
        for (let i = 0; i < authority.length; i += 1) {
            if (stringCharCodeAt(authority, i) > 0x7f) return "";
        }
        if (authority === "") return "";
        const useNativeUrl = NativeURLCtor !== null &&
            nativeUrlOriginGet !== null &&
            (scheme === "http" || scheme === "https" || scheme === "ws" || scheme === "wss");
        // Fallback path only: an interior control/space in the
        // authority fails closed (see the scan above). The native
        // parser path decides such inputs itself (and fails closed
        // on its own parse errors).
        if (authorityHadControl && !useNativeUrl) return "";
        // Native path: pristine captured `URL` constructor + `origin`
        // getter (never realm globals, never prototype methods on the
        // input) for the special web schemes, so default-port and
        // host normalization match Rust's `url::Url` exactly.
        if (useNativeUrl) {
            try {
                const parsed = new NativeURLCtor(input);
                const origin = reflectApply(nativeUrlOriginGet, parsed, []);
                if (typeof origin !== "string" || origin === "" || origin === "null") return "";
                return asciiLowerCase(origin);
            } catch {
                return "";
            }
        }
        authority = asciiLowerCase(authority);
        if (authority === "") return "";
        // Normalize the scheme-default port away (`:80` for http/ws,
        // `:443` for https/wss, including an empty port), handling
        // bracketed IPv6 literals, so `https://host:443/` and
        // `https://host/` produce the identical origin the native
        // parser reports.
        const defaultPort = scheme === "https" || scheme === "wss" ? 443 : 80;
        // Manual digit accumulation (never the global `Number`, which
        // guest code may have replaced); values above 65535 saturate
        // to a sentinel that only matters for the range check below.
        function portValue(text) {
            let value = 0;
            for (let i = 0; i < text.length; i += 1) {
                value = value * 10 + (stringCharCodeAt(text, i) - 48);
                if (value > 65535) return 65536;
            }
            return value;
        }
        function isAllDigits(text) {
            if (text.length === 0) return false;
            for (let i = 0; i < text.length; i += 1) {
                const code = stringCharCodeAt(text, i);
                if (code < 48 || code > 57) return false;
            }
            return true;
        }
        if (stringStartsWith(authority, "[")) {
            const close = stringIndexOf(authority, "]");
            if (close >= 0 && stringCharCodeAt(authority, close + 1) === 58) {
                const port = stringSlice(authority, close + 2);
                if (port === "" || (isAllDigits(port) && portValue(port) === defaultPort)) {
                    authority = stringSlice(authority, 0, close + 1);
                }
            }
        } else {
            const colon = stringLastIndexOf(authority, ":");
            if (colon > 0) {
                const port = stringSlice(authority, colon + 1);
                if (port === "" || (isAllDigits(port) && portValue(port) === defaultPort)) {
                    authority = stringSlice(authority, 0, colon);
                }
            }
        }
        if (authority === "") return "";
        // Reject invalid host/port characters and invalid ports
        // rather than deriving an origin the native parser would
        // reject or attribute to a different host.
        let host = authority;
        let portText = null;
        let bracketed = false;
        if (stringStartsWith(authority, "[")) {
            const close = stringIndexOf(authority, "]");
            if (close < 0) return "";
            bracketed = true;
            host = stringSlice(authority, 1, close);
            if (close + 1 < authority.length) {
                if (stringCharCodeAt(authority, close + 1) !== 58) return "";
                portText = stringSlice(authority, close + 2);
            }
        } else {
            const colon = stringLastIndexOf(authority, ":");
            if (colon >= 0) {
                host = stringSlice(authority, 0, colon);
                portText = stringSlice(authority, colon + 1);
            }
        }
        if (host === "") return "";
        for (let i = 0; i < host.length; i += 1) {
            const code = stringCharCodeAt(host, i);
            if (code > 0x7f || code <= 0x20 || code === 0x7f) return "";
            if (!bracketed && code === 58) return "";
            if (code === 35 || code === 47 || code === 60 || code === 62
                || code === 63 || code === 64 || code === 92 || code === 94 || code === 124) return "";
            if (!bracketed && (code === 91 || code === 93)) return "";
        }
        if (portText !== null && portText !== "") {
            if (!isAllDigits(portText)) return "";
            if (portValue(portText) > 65535) return "";
        }
        return scheme + "://" + authority;
    }

    // Prototype-safe allowlist membership: captured `Set` membership
    // (`setHas` bound at bootstrap), never `Array.prototype.includes`
    // or an index loop over a guest-reachable array, both of which
    // guest code could replace/spoof to authorize trace-header
    // propagation to a non-allowlisted origin.
    function propagateAllowed(origin) {
        if (origin === "") return false;
        return setHas(autoPropagateTo, origin);
    }

    function recordAutoMetrics(span, channelName, isError) {
        try {
            if (!span || weakHas(autoMetricDone, span)) return;
            weakAdd(autoMetricDone, span);
            const meter = getMeter("vael.auto-instrumentation");
            const held = spanRecordOf(span);
            const durationMs = held && typeof held.durationMs === "number" ? held.durationMs : 0;
            meter.histogram("vael_auto_duration_seconds")
                .record(durationMs / 1000, { channel: StringCtor(channelName) });
            if (isError) {
                meter.counter("vael_auto_errors_total")
                    .add(1, { channel: StringCtor(channelName) });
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

    // Private fetch instrumentation handler. `vael:fetch` calls begin()
    // before dispatching, injects ticket.headers (present only for an
    // allowlisted origin) onto the actual outgoing request, runs the real
    // fetch inside the child span via run(), and calls finish() on settle.
    // Execution control never leaves the trusted fetch wrapper: the handler
    // cannot substitute, wrap, or observe the fetch result.
    // Span URL for an auto-instrumented fetch: the 65,536-char length
    // gate runs FIRST (oversized URLs become a fixed safe placeholder
    // with zero scanning of raw input), and redaction ALWAYS precedes
    // truncation so truncation can never strip a trailing `@` and leak
    // userinfo (e.g. `https://user:pass@<very long>@host/`) into a span.
    function safeSpanUrl(url) {
        if (url.length > 65536) return "[redacted:url-too-long]";
        return truncateBytesNoSuffix(scrubUrlText(url, true), 2048);
    }

    const fetchInstrumentationHandler = freeze({
        __proto__: null,
        begin(url, method) {
            const attrs = { "diagnostics.channel": "vael:fetch" };
            if (typeof url === "string") {
                attrs.url = safeSpanUrl(url);
            }
            if (typeof method === "string" && method !== "") {
                attrs.method = truncateBytesNoSuffix(stripControl(method), 64);
            }
            const span = startSpan("vael:fetch", { kind: "client", attributes: attrs });
            let headers = null;
            // Oversized URLs incur zero scanning/parsing work here:
            // `originOf` rejects them before any scan, and the length
            // gate keeps even that call out of the traced-fetch path.
            const origin = typeof url === "string" && url.length <= 65536 ? originOf(url) : "";
            if (propagateAllowed(origin)) {
                const ctx = span.context();
                try {
                    headers = create(null);
                    headers.traceparent = formatTraceparent(ctx);
                    const state = normalizeTracestate(ctx.tracestate);
                    if (state) {
                        const serialized = serializeTracestate(state);
                        if (serialized) headers.tracestate = serialized;
                    }
                } catch {
                    headers = null;
                }
            }
            return freeze({ __proto__: null, span, headers });
        },
        run(ticket, fn) {
            const store = {
                __proto__: null,
                __vaelTelemetrySpan: true,
                span: ticket.span,
                context: ticket.span.context(),
            };
            return carrierRun(store, fn, undefined, []);
        },
        finish(ticket, isError, error) {
            const span = ticket && ticket.span;
            if (!span || weakHas(autoFinished, span)) return;
            weakAdd(autoFinished, span);
            try {
                if (isError) span.recordException(error || new NativeError("vael:fetch failed"));
            } catch { /* ignore */ }
            span.end();
            recordAutoMetrics(span, "vael:fetch", isError === true);
        },
    });

    function ensureDiagnosticsSubscriptions() {
        if (autoDcSubscribed) return true;
        const mod = diagnosticsModule();
        if (!mod || typeof mod.TracingChannel !== "function") return false;
        for (const channelName of autoChannels) {
            try {
                const channel = new mod.TracingChannel(StringCtor(channelName));
                if (!channel || typeof channel.subscribe !== "function") continue;
                const spanKey = "__vaelTelemetrySpanRecord";
                const finishSpan = (message, isError) => {
                    const span = message && message[spanKey];
                    if (!span) return;
                    try {
                        if (isError) span.recordException(message.error || new NativeError(StringCtor(channelName)));
                    } catch { /* ignore */ }
                    span.end();
                    recordAutoMetrics(span, StringCtor(channelName), isError);
                };
                const handler = {
                    start(message) {
                        const msg = message && typeof message === "object" ? message : null;
                        if (!msg) return;
                        try {
                            const attrs = {
                                "diagnostics.channel": StringCtor(channelName),
                            };
                            if (typeof msg.url === "string") {
                                attrs.url = safeSpanUrl(msg.url);
                            }
                            if (typeof msg.method === "string") {
                                attrs.method = truncateBytesNoSuffix(stripControl(msg.method), 64);
                            }
                            const span = startSpan(StringCtor(channelName), {
                                kind: "client",
                                attributes: attrs,
                            });
                            msg[spanKey] = span;
                            if (setSize(autoPropagateTo) > 0 && msg.headers
                                && typeof msg.headers === "object" && typeof msg.url === "string") {
                                const origin = originOf(msg.url);
                                if (propagateAllowed(origin)) {
                                    injectTraceHeaders(msg.headers, span.context());
                                }
                            }
                        } catch {
                            msg[spanKey] = null;
                        }
                    },
                    end(message) {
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
                arrayPush(autoSubscriptions, { channel, handler, name: StringCtor(channelName) });
            } catch {
                // Channel unavailable on this runtime; instrumentation is opt-in.
            }
        }
        autoDcSubscribed = true;
        return autoSubscriptions.length > 0;
    }

    function enableAutoInstrumentation(opts) {
        const options = opts && typeof opts === "object" ? opts : {};
        autoWanted = true;
        // Read `propagateTo` exactly ONCE, and only when it is an OWN
        // property: an inherited array must never authorize origins,
        // and a getter that returns a different array on a second
        // read (TOCTOU swap) can never smuggle entries past the
        // `arrayIsArray` check. A throwing getter propagates, exactly
        // as the single read would have before.
        const hasPropagateTo = hasOwn(options, "propagateTo");
        const rawPropagateTo = hasPropagateTo ? options.propagateTo : undefined;
        if (hasPropagateTo && arrayIsArray(rawPropagateTo)) {
            // Normalize allowlist entries through the exact same
            // `originOf` used for request URLs (backslash delimiters,
            // userinfo stripping, default-port removal, case), so an
            // entry can never match a request origin the native URL
            // parser would attribute to a different host.
            const normalizedPropagateTo = new makeSet();
            // Bound the index loop by `length` capped at
            // MAX_PROPAGATE_TO WITHOUT enumerating keys first:
            // `Object.keys` on a huge dense array would allocate
            // every key before the cap could apply. Only indices
            // `0..limit-1` are ever probed (each with `hasOwn`, so
            // holes never resolve through `Array.prototype` and
            // custom string properties on the array are ignored);
            // a huge sparse array such as
            // `const a = []; a[1e9] = "https://example.com"` costs
            // at most the capped probe count — never a
            // billion-step loop, never an O(n) key allocation.
            const MAX_PROPAGATE_TO = 1024;
            const len = rawPropagateTo.length;
            const limit = mathMin(typeof len === "number" && len > 0 ? len : 0, MAX_PROPAGATE_TO);
            for (let i = 0; i < limit; i += 1) {
                if (!hasOwn(rawPropagateTo, i)) continue;
                // Each present element is read exactly once.
                const entry = rawPropagateTo[i];
                if (typeof entry !== "string") continue;
                const normalized = originOf(entry);
                if (normalized !== "") setAdd(normalizedPropagateTo, normalized);
            }
            autoPropagateTo = normalizedPropagateTo;
        }
        if (arrayIsArray(options.channels) && options.channels.length > 0) {
            autoChannels = options.channels
                .filter((c) => typeof c === "string")
                .map((c) => StringCtor(c));
            if (autoChannels.length === 0) autoChannels = ["vael:fetch"];
        }
        // Wire the private fetch hook immediately: it needs no
        // node:diagnostics_channel module, so enabling before that import
        // (or without it entirely) still instruments vael:fetch. A handle
        // created while diagnostics was unavailable is never cached as
        // permanently disabled: every enable call retries subscription.
        if (fetchSlot) fetchSlot.handler = fetchInstrumentationHandler;
        const dcOk = ensureDiagnosticsSubscriptions();
        const enabledNow = dcOk || fetchSlot !== null;
        if (autoInstrumentation && autoInstrumentation.enabled === enabledNow) {
            return autoInstrumentation;
        }
        autoInstrumentation = freeze({
            __proto__: null,
            enabled: enabledNow,
            channels: freeze(autoChannels.slice()),
            disable() {
                return disableAutoInstrumentation();
            },
        });
        return autoInstrumentation;
    }

    function disableAutoInstrumentation() {
        if (!autoWanted && !autoInstrumentation) return false;
        for (const sub of autoSubscriptions) {
            try {
                if (typeof sub.channel.unsubscribe === "function") {
                    sub.channel.unsubscribe(sub.handler);
                }
            } catch {
                // Unsubscribe is best-effort; state is cleared either way.
            }
        }
        autoSubscriptions.length = 0;
        autoDcSubscribed = false;
        if (fetchSlot) fetchSlot.handler = null;
        autoInstrumentation = null;
        autoPropagateTo = new makeSet();
        autoWanted = false;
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

    const meterProviderBrand = new makeWeakSet();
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
        if (!spec || typeof spec !== "object") {
            throw typeErr("defineMeterProvider requires { onRecord?(sample), snapshot?() }");
        }
        const onRecordEntry = ownDataValue(spec, "onRecord");
        const snapshotEntry = ownDataValue(spec, "snapshot");
        const onRecordFn = !onRecordEntry.omit && typeof onRecordEntry.value === "function" ? onRecordEntry.value : null;
        const snapshotFn = !snapshotEntry.omit && typeof snapshotEntry.value === "function" ? snapshotEntry.value : null;
        if (!onRecordFn && !snapshotFn) {
            throw typeErr("defineMeterProvider requires { onRecord?(sample), snapshot?() }");
        }
        const nameEntry = ownDataValue(spec, "name");
        const flushEntry = ownDataValue(spec, "flush");
        const shutdownEntry = ownDataValue(spec, "shutdown");
        const flushFn = !flushEntry.omit && typeof flushEntry.value === "function" ? flushEntry.value : null;
        const shutdownFn = !shutdownEntry.omit && typeof shutdownEntry.value === "function" ? shutdownEntry.value : null;
        return brandMeterProvider({
            name: !nameEntry.omit && typeof nameEntry.value === "string" ? nameEntry.value : "custom-meter-provider",
            onRecord: onRecordFn ? (s) => onRecordFn(s) : undefined,
            snapshot: snapshotFn ? () => snapshotFn() : undefined,
            flush: flushFn ? () => flushFn() : undefined,
            shutdown: shutdownFn ? () => shutdownFn() : undefined,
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

    const memoryMeterBacking = new makeWeakMap();
    class MemoryMeterProvider {
        constructor() {
            this.name = "memory";
            weakMapSet(memoryMeterBacking, this, { items: [], bytes: 0 });
            brandMeterProvider(this);
        }

        get samples() {
            const backing = weakMapGet(memoryMeterBacking, this);
            return backing ? freeze(arraySlice(backing.items)) : freeze([]);
        }

        onRecord(sample) {
            if (!weakHas(meterProviderBrand, this)) {
                throw typeErr("MemoryMeterProvider.onRecord requires a MemoryMeterProvider receiver");
            }
            const backing = weakMapGet(memoryMeterBacking, this);
            if (backing) pushBounded(backing, detachedSnapshot(sample));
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

    const registryStates = new makeWeakMap();
    function regState(registry) {
        let state = weakMapGet(registryStates, registry);
        if (!state) {
            state = {
                instruments: new makeMap(),
                meters: new makeMap(),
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
        let cleaned = truncateUtf8(StringCtor(text), maxBytes);
        cleaned = stripControl(cleaned);
        cleaned = scrubUrlText(cleaned);
        cleaned = defaultRedactor.redact(cleaned);
        return truncateBytesNoSuffix(cleaned, maxBytes);
    }

    function sanitizeLabels(attrs) {
        const out = create(null);
        if (!attrs || typeof attrs !== "object") return out;
        const keys = arraySort(objectKeys(attrs));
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
                rawValue === undefined || rawValue === null ? "" : StringCtor(rawValue),
                MAX_LABEL_VALUE_BYTES,
            );
        }
        return out;
    }

    function seriesKeyOf(labels) {
        const keys = arraySort(objectKeys(labels));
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
                    timestamp: dateToIsoString(new DateCtor(dateNow())),
                });
            } catch {
                // Provider failures never break instrumentation call sites.
            }
        }
    }

    const instrumentBrand = new makeWeakSet();
    const instrumentStateMap = new makeWeakMap();
    function instrumentStateOf(instrument) {
        return weakMapGet(instrumentStateMap, instrument);
    }
    class Instrument {
        constructor(registry, meter, type, name, opts, noop) {
            this.meter = meter;
            this.type = type;
            this.name = name;
            this.description = opts && typeof opts.description === "string" ? opts.description : "";
            this.unit = opts && typeof opts.unit === "string" ? opts.unit : "";
            weakMapSet(instrumentStateMap, this, {
                registry,
                noop: noop === true,
                buckets: type === "histogram" ? normalizeBuckets(opts && opts.buckets) : null,
                series: new makeMap(),
                callback: null,
            });
            weakAdd(instrumentBrand, this);
        }

        _resolveSeries(attrs) {
            const st = instrumentStateOf(this);
            let labels = sanitizeLabels(attrs);
            let key = seriesKeyOf(labels);
            let series = mapGet(st.series, key);
            if (series) return { labels, entry: series };
            if (st.series.size >= MAX_SERIES - 1) {
                regState(st.registry).cardinalityOverflow += 1;
                labels = create(null);
                labels.__overflow = "true";
                key = seriesKeyOf(labels);
                series = mapGet(st.series, key);
                if (!series) {
                    series = newSeriesValue(this.type, st.buckets || DEFAULT_BUCKETS);
                    mapSet(st.series, key, { labels, data: series, startMs: undefined });
                }
                return { labels, entry: mapGet(st.series, key) };
            }
            series = newSeriesValue(this.type, st.buckets || DEFAULT_BUCKETS);
            const entry = { labels, data: series, startMs: undefined };
            mapSet(st.series, key, entry);
            return { labels, entry };
        }

        _recordValue(value, attrs) {
            if (!weakHas(instrumentBrand, this)) throw typeErr("Instrument method requires an Instrument receiver");
            if (instrumentStateOf(this).noop || !nativeIsFinite(value)) return;
            const { entry } = this._resolveSeries(attrs);
            const data = entry.data;
            if (this.type === "counter") {
                if (value < 0) return;
                if (entry.startMs === undefined) entry.startMs = dateNow();
                data.value += value;
            } else if (this.type === "upDownCounter" || this.type === "gauge"
                || this.type === "observableGauge") {
                if (this.type === "gauge" || this.type === "observableGauge") data.value = value;
                else {
                    if (entry.startMs === undefined) entry.startMs = dateNow();
                    data.value += value;
                }
            } else if (this.type === "histogram") {
                if (entry.startMs === undefined) entry.startMs = dateNow();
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
        if (!arrayIsArray(buckets) || buckets.length === 0) return DEFAULT_BUCKETS.slice();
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

    const meterBrand = new makeWeakSet();
    const meterStateMap = new makeWeakMap();
    function meterRegistryOf(meter) {
        const st = weakMapGet(meterStateMap, meter);
        return st ? st.registry : defaultRegistry;
    }
    class Meter {
        constructor(registry, name, opts) {
            this.name = name;
            this.description = opts && typeof opts.description === "string" ? opts.description : "";
            this.version = opts && typeof opts.version === "string" ? opts.version : undefined;
            weakMapSet(meterStateMap, this, { registry });
            weakAdd(meterBrand, this);
        }
        _assertBrand() {
            if (!weakHas(meterBrand, this)) throw typeErr("Meter method requires a Meter receiver");
        }

        counter(name, opts) {
            this._assertBrand();
            return obtainInstrument(meterRegistryOf(this), this.name, "counter", name, opts);
        }

        upDownCounter(name, opts) {
            this._assertBrand();
            return obtainInstrument(meterRegistryOf(this), this.name, "upDownCounter", name, opts);
        }

        gauge(name, opts) {
            this._assertBrand();
            return obtainInstrument(meterRegistryOf(this), this.name, "gauge", name, opts);
        }

        histogram(name, opts) {
            this._assertBrand();
            return obtainInstrument(meterRegistryOf(this), this.name, "histogram", name, opts);
        }

        observableGauge(name, callback, opts) {
            this._assertBrand();
            const instrument = obtainInstrument(
                meterRegistryOf(this), this.name, "observableGauge", name, opts,
            );
            if (typeof callback === "function") {
                instrumentStateOf(instrument).callback = callback;
            }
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
        const collected = new makeMap();
        const callback = instrumentStateOf(instrument).callback;
        if (typeof callback !== "function") return collected;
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
            callback(observer);
        } catch {
            // Observable callbacks must never break rendering.
        }
        return collected;
    }

    function instrumentSnapshot(registry) {
        const out = [];
        const instruments = arrayFrom(regState(registry).instruments.values()).sort((a, b) => {
            if (a.meter !== b.meter) return a.meter < b.meter ? -1 : 1;
            if (a.name !== b.name) return a.name < b.name ? -1 : 1;
            return a.type < b.type ? -1 : 1;
        });
        for (const instrument of instruments) {
            const seriesOut = [];
            if (instrument.type === "observableGauge") {
                const collected = collectObservableSeries(instrument);
                const keys = arrayFrom(collected.keys()).sort();
                for (const key of keys) {
                    const entry = collected.get(key);
                    arrayPush(seriesOut, {
                        labels: objectAssign({}, entry.labels),
                        value: entry.value,
                    });
                }
            } else {
                const held = instrumentStateOf(instrument).series;
                const keys = arrayFrom(held.keys()).sort();
                for (const key of keys) {
                    const entry = held.get(key);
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
        // Detached frozen copy: snapshots share no mutable state with the
        // live registry, so later recordings cannot rewrite a taken snapshot.
        return freeze({
            __proto__: null,
            timestamp: dateToIsoString(new DateCtor(dateNow())),
            instruments: freeze(instrumentSnapshot(registry).map((inst) => freeze({
                __proto__: null,
                meter: inst.meter,
                name: inst.name,
                type: inst.type,
                description: inst.description,
                unit: inst.unit,
                series: freeze(inst.series.map((s) => freeze({
                    __proto__: null,
                    labels: freeze(objectAssign(create(null), s.labels)),
                    value: s.value,
                    count: s.count,
                    sum: s.sum,
                    min: s.min,
                    max: s.max,
                    buckets: s.buckets
                        ? freeze(s.buckets.map((b) => freeze({ __proto__: null, bound: b.bound, count: b.count })))
                        : undefined,
                }))),
            }))),
            overflow: freeze({
                __proto__: null,
                cardinality: regState(registry).cardinalityOverflow,
                instruments: regState(registry).instrumentOverflow,
            }),
        });
    }

    function escapeLabelValue(value) {
        return StringCtor(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\n");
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
        return StringCtor(value);
    }

    function renderPrometheus(registryArg) {
        const registry = registryFrom(registryArg);
        const rst = regState(registry);
        const snapshot = instrumentSnapshot(registry);
        let out = "";
        // Unique exported families: registry identity includes meter+type,
        // but Prometheus exposition uses bare names (plus generated
        // _bucket/_sum/_count suffixes for histograms). First family in
        // deterministic snapshot order wins; later collisions are skipped
        // so no `# TYPE` name is ever declared twice.
        const declaredFamilies = new makeSet();
        for (const instrument of snapshot) {
            if (!PROM_NAME_RE.test(instrument.name)) continue;
            const familyNames = instrument.type === "histogram"
                ? [instrument.name, `${instrument.name}_bucket`, `${instrument.name}_sum`, `${instrument.name}_count`]
                : [instrument.name];
            let collides = false;
            for (const family of familyNames) {
                if (declaredFamilies.has(family)) {
                    collides = true;
                    break;
                }
            }
            if (collides) continue;
            for (const family of familyNames) setAdd(declaredFamilies, family);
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
                        const bound = bucket.bound === "+Inf" ? "+Inf" : StringCtor(bucket.bound);
                        out += `${instrument.name}_bucket${prometheusLabels(series.labels, { le: bound })} ${bucket.count}\n`;
                    }
                    out += `${instrument.name}_sum${prometheusLabels(series.labels)} ${series.sum}\n`;
                    out += `${instrument.name}_count${prometheusLabels(series.labels)} ${series.count}\n`;
                } else {
                    out += `${instrument.name}${prometheusLabels(series.labels)} ${formatMetricValue(series.value)}\n`;
                }
            }
        }
        if (rst.cardinalityOverflow > 0 && !declaredFamilies.has("vaelx_telemetry_metric_cardinality_overflow_total")) {
            out += "# TYPE vaelx_telemetry_metric_cardinality_overflow_total counter\n";
            out += `vaelx_telemetry_metric_cardinality_overflow_total ${rst.cardinalityOverflow}\n`;
        }
        if (rst.instrumentOverflow > 0 && !declaredFamilies.has("vaelx_telemetry_metric_overflow_instruments_total")) {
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

    // ------------------------------------------------------ OTLP integration seams
    // Bounded rotating metric collector used only by the opt-in OTLP meter
    // reader. Public `snapshotMetrics` keeps its original full immutable shape.
    function sortedOtelInstruments(registry) {
        const values = [];
        mapForEach(regState(registry).instruments, (value) => {
            arrayPush(values, value);
        });
        arraySort(values, (a, b) => {
            if (a.meter !== b.meter) return a.meter < b.meter ? -1 : 1;
            if (a.name !== b.name) return a.name < b.name ? -1 : 1;
            return a.type < b.type ? -1 : 1;
        });
        return values;
    }
    function sortedMapKeys(map) {
        const keys = [];
        mapForEach(map, (_value, key) => {
            arrayPush(keys, key);
        });
        arraySort(keys);
        return keys;
    }
    // Bounded rotating OTLP metric visitor. It pages instruments and series
    // before copying labels or histogram buckets, caps observable callbacks
    // and wall-clock work per tick, and resumes from an explicit cursor so a
    // large registry cannot stall the owner thread or starve later series.
    const OTEL_MAX_OBSERVABLE_CALLBACKS = 128;
    const OTEL_COLLECT_TIME_BUDGET_MS = 25;
    function collectOtelMetricPoints(maxPoints, cursor, nowMs) {
        const instruments = sortedOtelInstruments(defaultRegistry);
        const len = instruments.length;
        const limit = maxPoints > 0 ? maxPoints : 512;
        if (len === 0) {
            return {
                points: [],
                truncated: false,
                nextCursor: { instrumentIndex: 0, seriesKey: null },
                total: 0,
            };
        }
        let startIdx = 0;
        let startKey = null;
        if (cursor && typeof cursor === "object") {
            if (typeof cursor.instrumentIndex === "number" && nativeIsFinite(cursor.instrumentIndex)) {
                startIdx = mathFloor(cursor.instrumentIndex);
            }
            if (typeof cursor.seriesKey === "string") startKey = cursor.seriesKey;
        } else if (typeof cursor === "number" && nativeIsFinite(cursor) && cursor > 0) {
            startIdx = mathFloor(cursor) % len;
        }
        if (startIdx < 0 || startIdx >= len) startIdx = 0;
        const startTime = typeof nowMs === "number" && nativeIsFinite(nowMs) ? nowMs : dateNow();
        const points = [];
        let truncated = false;
        let nextCursor = { instrumentIndex: 0, seriesKey: null };
        let observableCallbacks = 0;
        let stopped = false;

        function indexForStart(keys, fromKey) {
            if (fromKey === null) return 0;
            let lo = 0;
            let hi = keys.length;
            while (lo < hi) {
                const mid = (lo + hi) >> 1;
                if (keys[mid] < fromKey) lo = mid + 1;
                else hi = mid;
            }
            return lo;
        }

        function visit(instrument, instrumentIndex, fromKey, beforeKey) {
            if (stopped) return;
            if (points.length >= limit) {
                truncated = true;
                nextCursor = { instrumentIndex, seriesKey: fromKey === null ? null : fromKey };
                stopped = true;
                return;
            }
            if (dateNow() - startTime >= OTEL_COLLECT_TIME_BUDGET_MS) {
                truncated = true;
                nextCursor = { instrumentIndex, seriesKey: fromKey };
                stopped = true;
                return;
            }
            if (instrument.type === "observableGauge") {
                if (observableCallbacks >= OTEL_MAX_OBSERVABLE_CALLBACKS) {
                    truncated = true;
                    nextCursor = { instrumentIndex, seriesKey: fromKey };
                    stopped = true;
                    return;
                }
                observableCallbacks += 1;
                const collected = collectObservableSeries(instrument);
                const keys = sortedMapKeys(collected);
                const from = indexForStart(keys, fromKey);
                for (let i = from; i < keys.length; i += 1) {
                    const key = keys[i];
                    if (beforeKey !== null && key >= beforeKey) break;
                    if ((i - from) % 64 === 0 && dateNow() - startTime >= OTEL_COLLECT_TIME_BUDGET_MS) {
                        truncated = true;
                        nextCursor = { instrumentIndex, seriesKey: key };
                        stopped = true;
                        return;
                    }
                    if (points.length >= limit) {
                        truncated = true;
                        nextCursor = { instrumentIndex, seriesKey: key };
                        stopped = true;
                        return;
                    }
                    const item = mapGet(collected, key);
                    arrayPush(points, {
                        meter: instrument.meter,
                        name: instrument.name,
                        type: instrument.type,
                        description: instrument.description,
                        unit: instrument.unit,
                        labels: objectAssign(create(null), item.labels),
                        value: item.value,
                    });
                }
                return;
            }
            const held = instrumentStateOf(instrument).series;
            if (held.size === 0) return;
            const keys = sortedMapKeys(held);
            const from = indexForStart(keys, fromKey);
            for (let i = from; i < keys.length; i += 1) {
                const key = keys[i];
                if (beforeKey !== null && key >= beforeKey) break;
                if ((i - from) % 64 === 0 && dateNow() - startTime >= OTEL_COLLECT_TIME_BUDGET_MS) {
                    truncated = true;
                    nextCursor = { instrumentIndex, seriesKey: key };
                    stopped = true;
                    return;
                }
                if (points.length >= limit) {
                    truncated = true;
                    nextCursor = { instrumentIndex, seriesKey: key };
                    stopped = true;
                    return;
                }
                const entry = mapGet(held, key);
                if (instrument.type === "histogram") {
                    const d = entry.data;
                    const point = {
                        meter: instrument.meter,
                        name: instrument.name,
                        type: instrument.type,
                        description: instrument.description,
                        unit: instrument.unit,
                        labels: objectAssign(create(null), entry.labels),
                        count: d.count,
                        sum: d.sum,
                        buckets: arrayMap(d.buckets, (b) => ({
                            bound: b.bound === Infinity ? "+Inf" : b.bound,
                            count: b.count,
                        })),
                    };
                    if (entry.startMs !== undefined) point.startMs = entry.startMs;
                    if (d.count > 0) {
                        point.min = d.min;
                        point.max = d.max;
                    }
                    arrayPush(points, point);
                } else {
                    const point = {
                        meter: instrument.meter,
                        name: instrument.name,
                        type: instrument.type,
                        description: instrument.description,
                        unit: instrument.unit,
                        labels: objectAssign(create(null), entry.labels),
                        value: entry.data.value,
                    };
                    if (instrument.type !== "gauge" && instrument.type !== "observableGauge") {
                        if (entry.startMs === undefined) continue;
                        point.startMs = entry.startMs;
                    }
                    arrayPush(points, point);
                }
            }
        }

        for (let idx = startIdx; idx < len && !stopped; idx += 1) {
            visit(instruments[idx], idx, idx === startIdx ? startKey : null, null);
        }
        if (!stopped) {
            truncated = false;
            nextCursor = { instrumentIndex: 0, seriesKey: null };
        }
        return { points, truncated, nextCursor, total: points.length };
    }

    function otelWeakMapGet(map, key) { return weakMapGet(map, key); }
    function otelWeakMapSet(map, key, value) { return weakMapSet(map, key, value); }
    function otelWeakMapDelete(map, key) { return weakMapDelete(map, key); }

    function captureDispatchPublic(kind, provider) {
        return captureDispatch(kind, provider);
    }

    function makeLogComposite(priorDispatch, binding) {
        const priorLevel = levelRank(priorDispatch.level, LEVEL_RANKS.trace);
        const bindingLevelRank = levelRank(binding.level, LEVEL_RANKS.trace);
        const provider = create(null);
        provider.name = "composite";
        defineProperty(provider, "level", {
            enumerable: true,
            configurable: false,
            get() {
                if (binding.active !== true) return priorDispatch.level;
                return priorLevel <= bindingLevelRank ? priorDispatch.level : binding.level;
            },
        });
        provider.emit = function compositeLogEmit(record) {
            const rank = levelRank(record && record.level, LEVEL_RANKS.trace);
            let priorError = null;
            let threw = false;
            if (rank >= priorLevel && typeof priorDispatch.emit === "function") {
                try { priorDispatch.emit(record); } catch (error) { threw = true; priorError = error; }
            }
            if (binding.active === true && rank >= bindingLevelRank
                && typeof binding.emit === "function") {
                try { binding.emit(record); } catch { /* OTLP cannot introduce a throw */ }
            }
            if (threw) throw priorError;
        };
        provider.flush = function compositeLogFlush(timeoutMs) {
            return combineOtelHooks(
                typeof priorDispatch.flush === "function" ? () => priorDispatch.flush() : null,
                typeof binding.flush === "function" ? () => binding.flush(timeoutMs) : null,
            );
        };
        provider.shutdown = function compositeLogShutdown(timeoutMs) {
            return typeof binding.shutdown === "function"
                ? binding.shutdown(timeoutMs)
                : promiseResolve(undefined);
        };
        return provider;
    }

    function makeTraceComposite(priorDispatch, binding) {
        const provider = create(null);
        provider.name = "composite";
        provider.onStart = function compositeOnStart(record) {
            let priorError = null;
            let threw = false;
            if (typeof priorDispatch.onStart === "function") {
                try { priorDispatch.onStart(record); } catch (error) { threw = true; priorError = error; }
            }
            if (binding.active === true && typeof binding.onStart === "function") {
                try { binding.onStart(record); } catch { /* ignore */ }
            }
            if (threw) throw priorError;
        };
        provider.onEnd = function compositeOnEnd(record) {
            let priorError = null;
            let threw = false;
            if (typeof priorDispatch.onEnd === "function") {
                try { priorDispatch.onEnd(record); } catch (error) { threw = true; priorError = error; }
            }
            if (binding.active === true && typeof binding.onEnd === "function") {
                try { binding.onEnd(record); } catch { /* ignore */ }
            }
            if (threw) throw priorError;
        };
        provider.flush = function compositeTraceFlush(timeoutMs) {
            return combineOtelHooks(
                typeof priorDispatch.flush === "function" ? () => priorDispatch.flush() : null,
                typeof binding.flush === "function" ? () => binding.flush(timeoutMs) : null,
            );
        };
        provider.shutdown = function compositeTraceShutdown(timeoutMs) {
            return typeof binding.shutdown === "function"
                ? binding.shutdown(timeoutMs)
                : promiseResolve(undefined);
        };
        return provider;
    }

    function makeMeterComposite(priorDispatch, binding) {
        const provider = create(null);
        provider.name = "composite";
        if (typeof priorDispatch.onRecord === "function") {
            provider.onRecord = function compositeOnRecord(sample) {
                let priorError = null;
                let threw = false;
                try { priorDispatch.onRecord(sample); } catch (error) { threw = true; priorError = error; }
                if (binding.active === true && typeof binding.onRecord === "function") {
                    try { binding.onRecord(sample); } catch { /* ignore */ }
                }
                if (threw) throw priorError;
            };
        }
        provider.snapshot = function compositeSnapshot() {
            if (typeof priorDispatch.snapshot === "function") return priorDispatch.snapshot();
            if (binding.active === true && typeof binding.snapshot === "function") return binding.snapshot();
            return snapshotMetrics();
        };
        provider.flush = function compositeMeterFlush(timeoutMs) {
            return combineOtelHooks(
                typeof priorDispatch.flush === "function" ? () => priorDispatch.flush() : null,
                typeof binding.flush === "function" ? () => binding.flush(timeoutMs) : null,
            );
        };
        provider.shutdown = function compositeMeterShutdown(timeoutMs) {
            return typeof binding.shutdown === "function"
                ? binding.shutdown(timeoutMs)
                : promiseResolve(undefined);
        };
        return provider;
    }

    function combineOtelHooks(first, second) {
        const hooks = [first, second];
        return new PromiseCtor((resolve, reject) => {
            let remaining = 0;
            if (first) remaining += 1;
            if (second) remaining += 1;
            let firstError = null;
            let finished = false;
            if (remaining === 0) {
                resolve();
                return;
            }
            const finish = () => {
                if (finished) return;
                remaining -= 1;
                if (remaining > 0) return;
                finished = true;
                if (firstError !== null) reject(firstError);
                else resolve();
            };
            for (let i = 0; i < hooks.length; i += 1) {
                const hook = hooks[i];
                if (!hook) continue;
                let result;
                try {
                    result = hook();
                } catch (error) {
                    if (firstError === null) firstError = error;
                    finish();
                    continue;
                }
                if (result !== null && (typeof result === "object" || typeof result === "function")
                    && typeof result.then === "function") {
                    try {
                        bootPromiseThen(promiseResolve(result), () => finish(), (error) => {
                            if (firstError === null) firstError = error;
                            finish();
                        });
                    } catch (error) {
                        if (firstError === null) firstError = error;
                        finish();
                    }
                } else {
                    finish();
                }
            }
        });
    }

    function beginOtelTransaction() {
        if (hostLockedInitially || logState.locked || traceState.locked || meterState.locked) {
            throw lockedError();
        }
        if (logState.busy || traceState.busy || meterState.busy || otelTransactionBusy) {
            throw vetoedError();
        }
        logState.busy = true;
        traceState.busy = true;
        meterState.busy = true;
        otelTransactionBusy = true;
        return create(null, { active: { value: true, writable: true, enumerable: true, configurable: true } });
    }
    function finishOtelTransaction(token) {
        if (!token || token.active !== true) return;
        token.active = false;
        logState.busy = false;
        traceState.busy = false;
        meterState.busy = false;
        otelTransactionBusy = false;
    }
    function prepareOtelProviders(token, bindings) {
        if (!token || token.active !== true) throw vetoedError();
        const logPrev = currentProvider(logState);
        const logPrevDispatch = logState.dispatch;
        const tracePrev = currentProvider(traceState);
        const tracePrevDispatch = traceState.dispatch;
        const meterPrev = currentProvider(meterState);
        const meterPrevDispatch = meterState.dispatch;
        const logCandidate = makeLogComposite(logPrevDispatch, bindings.log);
        const traceCandidate = makeTraceComposite(tracePrevDispatch, bindings.trace);
        const meterCandidate = makeMeterComposite(meterPrevDispatch, bindings.meter);
        // Freeze candidates before exposing them to guest veto callbacks so a
        // veto cannot introduce getters or mutate dispatch fields that would
        // run after native activation.
        freeze(logCandidate);
        freeze(traceCandidate);
        freeze(meterCandidate);
        const checkVeto = (state, candidate, previous) => {
            const veto = state.veto;
            if (!veto) return;
            let verdict;
            try {
                verdict = veto(candidate, previous);
            } catch {
                throw vetoedError();
            }
            if (verdict === false) throw vetoedError();
        };
        checkVeto(logState, logCandidate, logPrev);
        checkVeto(traceState, traceCandidate, tracePrev);
        checkVeto(meterState, meterCandidate, meterPrev);
        validateLogProvider(logCandidate);
        validateTracerProvider(traceCandidate);
        validateMeterProvider(meterCandidate);
        const record = create(null);
        record.log = create(null);
        record.log.candidate = logCandidate;
        record.log.priorProvider = logPrev;
        record.log.priorDispatch = logPrevDispatch;
        record.log.dispatch = null;
        record.trace = create(null);
        record.trace.candidate = traceCandidate;
        record.trace.priorProvider = tracePrev;
        record.trace.priorDispatch = tracePrevDispatch;
        record.trace.dispatch = null;
        record.meter = create(null);
        record.meter.candidate = meterCandidate;
        record.meter.priorProvider = meterPrev;
        record.meter.priorDispatch = meterPrevDispatch;
        record.meter.dispatch = null;
        return record;
    }

    function captureOtelProviders(token, record, bindings) {
        if (!token || token.active !== true) throw vetoedError();
        // Enable private bindings and capture every dispatch closure BEFORE
        // native activation, so the post-activation commit performs no
        // provider property reads or getter executions.
        if (bindings.log && typeof bindings.log.setActive === "function") bindings.log.setActive(true);
        if (bindings.trace && typeof bindings.trace.setActive === "function") bindings.trace.setActive(true);
        if (bindings.meter && typeof bindings.meter.setActive === "function") bindings.meter.setActive(true);
        record.log.dispatch = captureDispatch("log", record.log.candidate);
        record.trace.dispatch = captureDispatch("trace", record.trace.candidate);
        record.meter.dispatch = captureDispatch("meter", record.meter.candidate);
        return record;
    }

    function commitOtelProviders(token, record, bindings) {
        if (!token || token.active !== true) throw vetoedError();
        if (record.trace) {
            weakMapSet(providerSamplers, record.trace.candidate, bindings.trace);
        }
        if (bindings.meter && bindings.meter.reader) {
            weakMapSet(meterReaders, record.meter.candidate, bindings.meter.reader);
        }
        const logDispatch = record.log.dispatch;
        const traceDispatch = record.trace.dispatch;
        const meterDispatch = record.meter.dispatch;
        if (!logDispatch || !traceDispatch || !meterDispatch) throw vetoedError();
        logState.provider = record.log.candidate;
        logState.dispatch = logDispatch;
        logState.facade = null;
        traceState.provider = record.trace.candidate;
        traceState.dispatch = traceDispatch;
        traceState.facade = null;
        meterState.provider = record.meter.candidate;
        meterState.dispatch = meterDispatch;
        meterState.facade = null;
        const prevMeterReader = weakMapGet(meterReaders, record.meter.priorProvider);
        if (prevMeterReader && prevMeterReader !== (bindings.meter && bindings.meter.reader)
            && typeof prevMeterReader.stop === "function") {
            try { prevMeterReader.stop(); } catch { /* best effort */ }
        }
        return record;
    }

    function discardOtelProviders(bindings) {
        if (!bindings) return;
        deactivateOtelProviderBinding(bindings.log);
        deactivateOtelProviderBinding(bindings.trace);
        deactivateOtelProviderBinding(bindings.meter);
    }

    function deactivateOtelProviderBinding(binding) {
        if (binding && typeof binding.deactivate === "function") {
            try { binding.deactivate(); } catch { /* best effort */ }
        }
    }

    function restoreOtelProviders(record, bindings) {
        const states = [
            ["log", logState, record.log, bindings && bindings.log],
            ["trace", traceState, record.trace, bindings && bindings.trace],
            ["meter", meterState, record.meter, bindings && bindings.meter],
        ];
        const pending = create(null);
        let pendingCount = 0;
        for (let i = 0; i < states.length; i += 1) {
            const entry = states[i];
            if (entry[2] && entry[1].provider === entry[2].candidate) {
                pending[pendingCount] = entry;
                pendingCount += 1;
            }
        }
        // Always make the OTLP binding inert first.
        for (let i = 0; i < states.length; i += 1) {
            deactivateOtelProviderBinding(states[i][3]);
        }
        if (pendingCount === 0) return false;
        let blocked = hostLockedInitially || otelTransactionBusy;
        for (let i = 0; i < pendingCount; i += 1) {
            const state = pending[i][1];
            if (state.locked || state.busy) blocked = true;
        }
        if (!blocked) {
            logState.busy = true;
            traceState.busy = true;
            meterState.busy = true;
            otelTransactionBusy = true;
            try {
                let vetoDenied = false;
                for (let i = 0; i < pendingCount; i += 1) {
                    const state = pending[i][1];
                    const entry = pending[i][2];
                    if (!state.veto) continue;
                    let verdict;
                    try {
                        verdict = state.veto(entry.priorProvider, entry.candidate);
                    } catch {
                        vetoDenied = true;
                        break;
                    }
                    if (verdict === false) {
                        vetoDenied = true;
                        break;
                    }
                }
                if (!vetoDenied) {
                    for (let i = 0; i < pendingCount; i += 1) {
                        const kind = pending[i][0];
                        const entry = pending[i][2];
                        if (kind === "meter") {
                            const priorReader = weakMapGet(meterReaders, entry.priorProvider);
                            if (priorReader && typeof priorReader.start === "function") {
                                try { priorReader.start(); } catch { vetoDenied = true; break; }
                            }
                        }
                    }
                }
                if (!vetoDenied) {
                    for (let i = 0; i < pendingCount; i += 1) {
                        const kind = pending[i][0];
                        const state = pending[i][1];
                        const entry = pending[i][2];
                        state.provider = entry.priorProvider;
                        state.dispatch = entry.priorDispatch;
                        state.facade = null;
                        if (kind === "trace") weakMapDelete(providerSamplers, entry.candidate);
                        if (kind === "meter") {
                            const priorReader = weakMapGet(meterReaders, entry.priorProvider);
                            const candidateReader = record.meter && bindings && bindings.meter
                                ? bindings.meter.reader
                                : undefined;
                            if (priorReader && typeof priorReader.start === "function") {
                                try { priorReader.start(); } catch { /* best effort */ }
                            }
                            if (candidateReader && typeof candidateReader.stop === "function") {
                                try { candidateReader.stop(); } catch { /* best effort */ }
                            }
                        }
                    }
                    return true;
                }
            } finally {
                logState.busy = false;
                traceState.busy = false;
                meterState.busy = false;
                otelTransactionBusy = false;
            }
        }
        // Denied: leave wrappers active as pass-throughs with no sampler/timer.
        for (let i = 0; i < pendingCount; i += 1) {
            const kind = pending[i][0];
            const state = pending[i][1];
            const entry = pending[i][2];
            const binding = pending[i][3];
            weakMapDelete(providerSamplers, entry.candidate);
            if (kind === "meter") {
                const reader = weakMapGet(meterReaders, entry.candidate);
                if (reader && typeof reader.stop === "function") {
                    try { reader.stop(); } catch { /* best effort */ }
                }
            }
            if (!state.locked) {
                try {
                    state.dispatch = captureDispatch(kind, entry.candidate);
                } catch { /* leave previous dispatch */ }
                state.facade = null;
            }
            if (binding && typeof binding.setActive === "function") binding.setActive(false);
        }
        return false;
    }

    function registerSampler(provider, binding) {
        if (provider && typeof provider === "object") weakMapSet(providerSamplers, provider, binding);
    }
    function unregisterSampler(provider) {
        if (provider && typeof provider === "object") weakMapDelete(providerSamplers, provider);
    }
    function registerMeterReader(provider, reader) {
        if (provider && typeof provider === "object") weakMapSet(meterReaders, provider, reader);
    }
    function unregisterMeterReader(provider) {
        if (provider && typeof provider === "object") weakMapDelete(meterReaders, provider);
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

    const otelInternals = freeze({
        __proto__: null,
        primordials: hostPrimordials,
        TelemetryError,
        isHostLocked: () => hostLockedInitially,
        lockedError: () => lockedError(),
        vetoedError: () => vetoedError(),
        runOutsideContext: (fn) => carrierRun(undefined, fn, undefined, []),
        beginOtelTransaction,
        finishOtelTransaction,
        prepareOtelProviders,
        captureOtelProviders,
        commitOtelProviders,
        discardOtelProviders,
        restoreOtelProviders,
        registerSampler,
        unregisterSampler,
        registerMeterReader,
        unregisterMeterReader,
        collectOtelMetricPoints,
        snapshotMetrics,
        redactValue: (value) => redactValue(value, 0, defaultRedactor),
        boundedFields: (source) => boundedFields(source, defaultRedactor),
        cleanMessage: (text) => cleanMessage(text, defaultRedactor),
        sanitizeLabels,
        isSensitiveKey,
        REDACTED,
        normalizeTracestate,
        serializeTracestate,
        normalizeStatus,
        levelRank,
        levelName,
        LEVEL_RANKS,
        isHexLower,
        isAllZero,
        ownDataValue,
        objectKeys,
        hasOwn,
        cleanText: (text, maxBytes) => sanitizeLabelPart(text, maxBytes || MAX_STRING_BYTES),
        dateNow,
        maxAttrs: MAX_ATTRS,
        maxStringBytes: MAX_STRING_BYTES,
        maxMessageBytes: MAX_MESSAGE_BYTES,
    });

    let otelModule = null;
    if (typeof host.installOtel === "function" && host.otelOps && typeof host.otelOps === "object") {
        otelModule = host.installOtel(host.otelOps, otelInternals);
    }

    const telemetryBundle = {
        __proto__: null,
        log: logModule,
        trace: traceModule,
        metrics: metricsModule,
    };
    if (otelModule) telemetryBundle.otel = otelModule;
    return freeze(telemetryBundle);
}
