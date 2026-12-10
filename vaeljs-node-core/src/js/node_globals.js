function installNodeGlobals(nodeModules) {
    "use strict";

    // Opt-in Node.js globals. Evaluated only when node globals are enabled.
    // Nothing here runs, and nothing is written to globalThis, unless this
    // function is called. The call site invokes it as a parenthesized function
    // expression so the declaration is not a discarded arrow (CodeQL
    // js/useless-expression, #514).

    const MAX_LISTENERS = 1024;
    const MAX_EVENT_TYPE_LENGTH = 1024;
    const hasOwn = Object.prototype.hasOwnProperty;

    function defineGlobal(name, value, enumerable) {
        if (value === undefined) {
            return;
        }
        const existing = Object.getOwnPropertyDescriptor(globalThis, name);
        if (existing && existing.configurable === false) {
            return;
        }
        Object.defineProperty(globalThis, name, {
            value: value,
            writable: true,
            configurable: true,
            enumerable: enumerable,
        });
    }

    // Node installs these as accessors (`writable` is undefined). The setter
    // updates a backing slot so a later read sees the assignment and the
    // descriptor stays an accessor. `crypto` has no setter: assignment throws
    // TypeError in strict mode.
    function defineReplaceable(name, value, enumerable) {
        if (value === undefined) {
            return;
        }
        const existing = Object.getOwnPropertyDescriptor(globalThis, name);
        if (existing && existing.configurable === false) {
            return;
        }
        let current = value;
        Object.defineProperty(globalThis, name, {
            configurable: true,
            enumerable: enumerable,
            get: function getValue() {
                return current;
            },
            set: function setValue(next) {
                current = next;
            },
        });
    }

    function defineGetter(name, value, enumerable) {
        if (value === undefined || value === null) {
            return;
        }
        const existing = Object.getOwnPropertyDescriptor(globalThis, name);
        if (existing && existing.configurable === false) {
            return;
        }
        Object.defineProperty(globalThis, name, {
            configurable: true,
            enumerable: enumerable,
            get: function getValue() {
                return value;
            },
        });
    }

    function readModule(key) {
        if (nodeModules === null || nodeModules === undefined) {
            return undefined;
        }
        if (typeof nodeModules !== "object" && typeof nodeModules !== "function") {
            return undefined;
        }
        if (!hasOwn.call(nodeModules, key)) {
            return undefined;
        }
        const mod = nodeModules[key];
        if (mod === null || mod === undefined) {
            return undefined;
        }
        return mod;
    }

    function readExport(mod, name) {
        if (mod === null || mod === undefined) {
            return undefined;
        }
        if (typeof mod !== "object" && typeof mod !== "function") {
            return undefined;
        }
        if (hasOwn.call(mod, name)) {
            return mod[name];
        }
        const fallback = mod.default;
        if (
            fallback !== null &&
            fallback !== undefined &&
            fallback !== mod &&
            (typeof fallback === "object" || typeof fallback === "function") &&
            hasOwn.call(fallback, name)
        ) {
            return fallback[name];
        }
        return undefined;
    }

    function processBinding(mod) {
        if (mod === null || mod === undefined) {
            return undefined;
        }
        if (typeof mod.cwd === "function" || hasOwn.call(mod, "argv")) {
            return mod;
        }
        const fallback = mod.default;
        if (
            fallback !== null &&
            fallback !== undefined &&
            (typeof fallback.cwd === "function" || hasOwn.call(fallback, "argv"))
        ) {
            return fallback;
        }
        return undefined;
    }

    function installExport(mod, name, enumerable) {
        defineGlobal(name, readExport(mod, name), enumerable);
    }

    defineGlobal("global", globalThis, true);

    const processMod = readModule("node:process");
    defineReplaceable("process", processBinding(processMod), false);

    const bufferMod = readModule("node:buffer");
    defineReplaceable("Buffer", readExport(bufferMod, "Buffer"), false);
    installExport(bufferMod, "Blob", false);
    installExport(bufferMod, "atob", true);
    installExport(bufferMod, "btoa", true);

    const timersMod = readModule("node:timers");
    const timerSetTimeout = readExport(timersMod, "setTimeout");
    const timerClearTimeout = readExport(timersMod, "clearTimeout");
    installExport(timersMod, "setTimeout", true);
    installExport(timersMod, "clearTimeout", true);
    installExport(timersMod, "setInterval", true);
    installExport(timersMod, "clearInterval", true);
    installExport(timersMod, "setImmediate", true);
    installExport(timersMod, "clearImmediate", true);

    const urlMod = readModule("node:url");
    installExport(urlMod, "URL", false);
    installExport(urlMod, "URLSearchParams", false);

    const utilMod = readModule("node:util");
    installExport(utilMod, "TextEncoder", false);
    installExport(utilMod, "TextDecoder", false);

    const cryptoMod = readModule("node:crypto");
    const webcrypto = readExport(cryptoMod, "webcrypto");
    defineGetter("crypto", webcrypto, true);

    const perfMod = readModule("node:perf_hooks");
    defineReplaceable("performance", readExport(perfMod, "performance"), true);
    installExport(perfMod, "PerformanceEntry", false);
    installExport(perfMod, "PerformanceMark", false);
    installExport(perfMod, "PerformanceMeasure", false);
    installExport(perfMod, "PerformanceObserver", false);

    const streamWebMod = readModule("node:stream/web");
    installExport(streamWebMod, "ReadableStream", false);
    installExport(streamWebMod, "ReadableStreamDefaultController", false);
    installExport(streamWebMod, "ReadableStreamDefaultReader", false);
    installExport(streamWebMod, "WritableStream", false);
    installExport(streamWebMod, "WritableStreamDefaultController", false);
    installExport(streamWebMod, "WritableStreamDefaultWriter", false);
    installExport(streamWebMod, "TransformStream", false);
    installExport(streamWebMod, "TransformStreamDefaultController", false);
    installExport(streamWebMod, "ByteLengthQueuingStrategy", false);
    installExport(streamWebMod, "CountQueuingStrategy", false);

    // Legacy WebIDL name → code table, including the historical aliases
    // QuickJS's built-in DOMException already exposes.
    const DOM_EXCEPTION_CODES = {
        IndexSizeError: 1,
        DOMStringSizeError: 2,
        HierarchyRequestError: 3,
        WrongDocumentError: 4,
        InvalidCharacterError: 5,
        NoDataAllowedError: 6,
        NoModificationAllowedError: 7,
        NotFoundError: 8,
        NotSupportedError: 9,
        InUseAttributeError: 10,
        InvalidStateError: 11,
        SyntaxError: 12,
        InvalidModificationError: 13,
        NamespaceError: 14,
        InvalidAccessError: 15,
        ValidationError: 16,
        TypeMismatchError: 17,
        SecurityError: 18,
        NetworkError: 19,
        AbortError: 20,
        URLMismatchError: 21,
        QuotaExceededError: 22,
        TimeoutError: 23,
        InvalidNodeTypeError: 24,
        DataCloneError: 25,
    };

    const DOM_EXCEPTION_ERR = [
        ["INDEX_SIZE_ERR", 1],
        ["DOMSTRING_SIZE_ERR", 2],
        ["HIERARCHY_REQUEST_ERR", 3],
        ["WRONG_DOCUMENT_ERR", 4],
        ["INVALID_CHARACTER_ERR", 5],
        ["NO_DATA_ALLOWED_ERR", 6],
        ["NO_MODIFICATION_ALLOWED_ERR", 7],
        ["NOT_FOUND_ERR", 8],
        ["NOT_SUPPORTED_ERR", 9],
        ["INUSE_ATTRIBUTE_ERR", 10],
        ["INVALID_STATE_ERR", 11],
        ["SYNTAX_ERR", 12],
        ["INVALID_MODIFICATION_ERR", 13],
        ["NAMESPACE_ERR", 14],
        ["INVALID_ACCESS_ERR", 15],
        ["VALIDATION_ERR", 16],
        ["TYPE_MISMATCH_ERR", 17],
        ["SECURITY_ERR", 18],
        ["NETWORK_ERR", 19],
        ["ABORT_ERR", 20],
        ["URL_MISMATCH_ERR", 21],
        ["QUOTA_EXCEEDED_ERR", 22],
        ["TIMEOUT_ERR", 23],
        ["INVALID_NODE_TYPE_ERR", 24],
        ["DATA_CLONE_ERR", 25],
    ];

    function defineDomConstant(target, name, code) {
        Object.defineProperty(target, name, {
            value: code,
            writable: false,
            enumerable: true,
            configurable: false,
        });
    }

    function installDomExceptionConstants(ctor) {
        for (let i = 0; i < DOM_EXCEPTION_ERR.length; i++) {
            const pair = DOM_EXCEPTION_ERR[i];
            defineDomConstant(ctor, pair[0], pair[1]);
            defineDomConstant(ctor.prototype, pair[0], pair[1]);
        }
    }

    function domExceptionCode(name) {
        if (typeof name !== "string") {
            return 0;
        }
        if (!hasOwn.call(DOM_EXCEPTION_CODES, name)) {
            return 0;
        }
        return DOM_EXCEPTION_CODES[name];
    }

    let DomExceptionCtor = globalThis.DOMException;
    if (typeof DomExceptionCtor !== "function") {
        class DOMException extends Error {
            constructor(message = "", name = "Error") {
                const msg = message === undefined ? "" : String(message);
                const errName = name === undefined || name === "" ? "Error" : String(name);
                super(msg);
                this.name = errName;
                this.message = msg;
                Object.defineProperty(this, "code", {
                    value: domExceptionCode(errName),
                    writable: true,
                    configurable: true,
                    enumerable: false,
                });
            }
        }
        installDomExceptionConstants(DOMException);
        DomExceptionCtor = DOMException;
        defineGlobal("DOMException", DOMException, false);
    }

    function nowMs() {
        const perf = globalThis.performance;
        if (perf !== null && perf !== undefined && typeof perf.now === "function") {
            try {
                const value = perf.now();
                if (typeof value === "number" && Number.isFinite(value)) {
                    return value;
                }
            } catch (_err) {
                // Fall through to Date.now when the host clock throws.
            }
        }
        return Date.now();
    }

    function eventType(type) {
        const text = String(type);
        if (text.length > MAX_EVENT_TYPE_LENGTH) {
            throw new TypeError("Event type exceeds the maximum length");
        }
        return text;
    }

    function boolFlag(value) {
        return Boolean(value);
    }

    const eventState = new WeakMap();

    function eventRecord(event) {
        let record = eventState.get(event);
        if (record === undefined) {
            record = {
                type: "",
                bubbles: false,
                cancelable: false,
                composed: false,
                defaultPrevented: false,
                timeStamp: 0,
                target: null,
                currentTarget: null,
                eventPhase: 0,
                stopPropagationFlag: false,
                stopImmediatePropagationFlag: false,
                dispatching: false,
            };
            eventState.set(event, record);
        }
        return record;
    }

    class Event {
        constructor(type, init = {}) {
            if (new.target === undefined) {
                throw new TypeError("Event constructor requires 'new'");
            }
            const options = init === null || init === undefined ? {} : init;
            if (typeof options !== "object") {
                throw new TypeError("Event init must be an object");
            }
            const record = eventRecord(this);
            record.type = eventType(type);
            record.bubbles = boolFlag(options.bubbles);
            record.cancelable = boolFlag(options.cancelable);
            record.composed = boolFlag(options.composed);
            record.timeStamp = nowMs();
            Object.defineProperty(this, "isTrusted", {
                value: false,
                writable: false,
                configurable: true,
                enumerable: true,
            });
        }

        get type() {
            return eventRecord(this).type;
        }

        get bubbles() {
            return eventRecord(this).bubbles;
        }

        get cancelable() {
            return eventRecord(this).cancelable;
        }

        get composed() {
            return eventRecord(this).composed;
        }

        get defaultPrevented() {
            return eventRecord(this).defaultPrevented;
        }

        get timeStamp() {
            return eventRecord(this).timeStamp;
        }

        get target() {
            return eventRecord(this).target;
        }

        get currentTarget() {
            return eventRecord(this).currentTarget;
        }

        get srcElement() {
            return eventRecord(this).target;
        }

        get eventPhase() {
            return eventRecord(this).eventPhase;
        }

        get cancelBubble() {
            return eventRecord(this).stopPropagationFlag;
        }

        set cancelBubble(value) {
            if (value) {
                this.stopPropagation();
            }
        }

        get returnValue() {
            return !eventRecord(this).defaultPrevented;
        }

        set returnValue(value) {
            if (!value) {
                this.preventDefault();
            }
        }

        preventDefault() {
            const record = eventRecord(this);
            if (record.cancelable) {
                record.defaultPrevented = true;
            }
        }

        stopPropagation() {
            eventRecord(this).stopPropagationFlag = true;
        }

        stopImmediatePropagation() {
            const record = eventRecord(this);
            record.stopPropagationFlag = true;
            record.stopImmediatePropagationFlag = true;
        }

        composedPath() {
            const target = eventRecord(this).target;
            if (target === null || target === undefined) {
                return [];
            }
            return [target];
        }
    }

    Event.NONE = 0;
    Event.CAPTURING_PHASE = 1;
    Event.AT_TARGET = 2;
    Event.BUBBLING_PHASE = 3;

    class CustomEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            const detail = init === null || init === undefined ? null : init.detail;
            Object.defineProperty(this, "detail", {
                value: detail === undefined ? null : detail,
                writable: false,
                configurable: true,
                enumerable: true,
            });
        }
    }

    const listenerState = new WeakMap();

    function listenerBucket(target) {
        let bucket = listenerState.get(target);
        if (bucket === undefined) {
            bucket = { count: 0, types: new Map() };
            listenerState.set(target, bucket);
        }
        return bucket;
    }

    function captureFlag(options) {
        if (options === true) {
            return true;
        }
        if (options !== null && typeof options === "object" && options.capture === true) {
            return true;
        }
        return false;
    }

    function onceFlag(options) {
        return options !== null && typeof options === "object" && options.once === true;
    }

    function signalOption(options) {
        if (options === null || typeof options !== "object") {
            return undefined;
        }
        if (!hasOwn.call(options, "signal")) {
            return undefined;
        }
        return options.signal;
    }

    function invokeListener(target, listener, event) {
        if (typeof listener === "function") {
            listener.call(target, event);
            return;
        }
        if (
            listener !== null &&
            typeof listener === "object" &&
            typeof listener.handleEvent === "function"
        ) {
            listener.handleEvent(event);
        }
    }

    class EventTarget {
        constructor() {
            if (new.target === undefined) {
                throw new TypeError("EventTarget constructor requires 'new'");
            }
            listenerBucket(this);
        }

        addEventListener(type, listener, options) {
            if (listener === null || listener === undefined) {
                return;
            }
            const callable =
                typeof listener === "function" ||
                (typeof listener === "object" && typeof listener.handleEvent === "function");
            if (!callable) {
                return;
            }
            const name = eventType(type);
            const capture = captureFlag(options);
            const signal = signalOption(options);
            if (signal !== undefined && signal !== null) {
                if (typeof signal !== "object" || typeof signal.addEventListener !== "function") {
                    throw new TypeError("options.signal must be an AbortSignal");
                }
                if (signal.aborted === true) {
                    return;
                }
            }
            const bucket = listenerBucket(this);
            let list = bucket.types.get(name);
            if (list === undefined) {
                list = [];
                bucket.types.set(name, list);
            }
            for (let i = 0; i < list.length; i++) {
                const existing = list[i];
                if (existing.listener === listener && existing.capture === capture) {
                    return;
                }
            }
            if (bucket.count >= MAX_LISTENERS) {
                throw new TypeError("EventTarget listener cap exceeded");
            }
            const entry = {
                listener: listener,
                capture: capture,
                once: onceFlag(options),
            };
            list.push(entry);
            bucket.count += 1;
            if (signal !== undefined && signal !== null && typeof signal.addEventListener === "function") {
                const target = this;
                const remove = function removeFollowedListener() {
                    target.removeEventListener(name, listener, capture);
                };
                // Abort steps run inside markAborted before "abort" listeners,
                // so a throw or stopImmediatePropagation cannot skip removal.
                // A foreign signal has no step list; follow its abort event.
                if (!addAbortAlgorithm(signal, remove)) {
                    signal.addEventListener("abort", remove, { once: true });
                }
            }
        }

        removeEventListener(type, listener, options) {
            if (listener === null || listener === undefined) {
                return;
            }
            const name = eventType(type);
            const capture = captureFlag(options);
            const bucket = listenerState.get(this);
            if (bucket === undefined) {
                return;
            }
            const list = bucket.types.get(name);
            if (list === undefined) {
                return;
            }
            for (let i = 0; i < list.length; i++) {
                const entry = list[i];
                if (entry.listener === listener && entry.capture === capture) {
                    list.splice(i, 1);
                    bucket.count -= 1;
                    if (list.length === 0) {
                        bucket.types.delete(name);
                    }
                    return;
                }
            }
        }

        dispatchEvent(event) {
            if (!(event instanceof Event)) {
                throw new TypeError("Failed to execute 'dispatchEvent': parameter 1 is not of type 'Event'");
            }
            const record = eventRecord(event);
            if (record.dispatching) {
                throw new DomExceptionCtor("The event is already being dispatched", "InvalidStateError");
            }
            const name = record.type;
            const bucket = listenerBucket(this);
            const list = bucket.types.get(name);
            const snapshot = list === undefined ? [] : list.slice();
            record.dispatching = true;
            record.target = this;
            record.currentTarget = this;
            record.eventPhase = Event.AT_TARGET;
            try {
                for (let i = 0; i < snapshot.length; i++) {
                    if (record.stopImmediatePropagationFlag) {
                        break;
                    }
                    const entry = snapshot[i];
                    const live = bucket.types.get(name);
                    if (live === undefined || live.indexOf(entry) === -1) {
                        continue;
                    }
                    if (entry.once) {
                        this.removeEventListener(name, entry.listener, entry.capture);
                    }
                    try {
                        invokeListener(this, entry.listener, event);
                    } catch (err) {
                        // A throwing listener must not abort dispatch or skip
                        // siblings. Reporting is asynchronous and non-fatal:
                        // both engines fail the script on an uncaught microtask
                        // or timer callback, so this must not rethrow.
                        reportListenerException(err);
                    }
                }
            } finally {
                record.currentTarget = null;
                record.eventPhase = Event.NONE;
                record.dispatching = false;
            }
            return !record.defaultPrevented;
        }
    }

    const kAbortConstruct = Symbol("vael.abort.signal");
    const signalState = new WeakMap();

    function abortReason(reason, name, message) {
        if (arguments.length > 0 && reason !== undefined) {
            return reason;
        }
        return new DomExceptionCtor(message, name);
    }

    function listenerErrorText(error) {
        if (error instanceof Error) {
            const name = typeof error.name === "string" && error.name.length > 0 ? error.name : "Error";
            const message = typeof error.message === "string" ? error.message : "";
            return message.length > 0 ? name + ": " + message : name;
        }
        try {
            return String(error);
        } catch (_err) {
            return "listener exception";
        }
    }

    // Report a listener or abort-step failure without letting it escape the
    // caller. Node emits `uncaughtException` asynchronously. Rethrowing into
    // queueMicrotask or a timer fails the script on both engines, so an
    // unhandled report is printed and does not reject the run.
    function reportListenerException(error) {
        const report = function reportListenerExceptionNow() {
            try {
                const reporter = globalThis.reportError;
                if (typeof reporter === "function") {
                    reporter(error);
                    return;
                }
            } catch (_err) {
                // A throwing reportError must not become fatal.
            }
            try {
                const proc = globalThis.process;
                if (proc !== null && proc !== undefined && typeof proc.emit === "function") {
                    if (proc.emit("uncaughtException", error) === true) {
                        return;
                    }
                }
            } catch (_err) {
                // A throwing uncaughtException listener is already isolated.
                return;
            }
            try {
                const con = globalThis.console;
                if (con !== null && con !== undefined && typeof con.error === "function") {
                    con.error(listenerErrorText(error));
                }
            } catch (_err) {
                // Reporting is best-effort.
            }
        };
        try {
            if (typeof queueMicrotask === "function") {
                queueMicrotask(report);
                return;
            }
        } catch (_err) {
            // Fall through to a synchronous report.
        }
        report();
    }

    function addAbortAlgorithm(signal, algorithm) {
        const state = signalState.get(signal);
        if (state === undefined) {
            return false;
        }
        if (state.aborted) {
            try {
                algorithm();
            } catch (err) {
                reportListenerException(err);
            }
            return true;
        }
        state.algorithms.push(algorithm);
        return true;
    }

    function removeAbortAlgorithm(signal, algorithm) {
        const state = signalState.get(signal);
        if (state === undefined) {
            return;
        }
        const list = state.algorithms;
        const index = list.indexOf(algorithm);
        if (index !== -1) {
            list.splice(index, 1);
        }
    }

    function markAborted(signal, reason) {
        const state = signalState.get(signal);
        if (state === undefined || state.aborted) {
            return;
        }
        state.aborted = true;
        state.reason = reason;
        if (state.timer !== undefined && typeof timerClearTimeout === "function") {
            const timer = state.timer;
            state.timer = undefined;
            try {
                timerClearTimeout(timer);
            } catch (_err) {
                // Clearing the timeout must not skip abort steps.
            }
        }
        const algorithms = state.algorithms;
        state.algorithms = [];
        for (let i = 0; i < algorithms.length; i++) {
            try {
                algorithms[i]();
            } catch (err) {
                reportListenerException(err);
            }
        }
        signal.dispatchEvent(new Event("abort"));
    }

    class AbortSignal extends EventTarget {
        constructor(token) {
            super();
            if (token !== kAbortConstruct) {
                throw new TypeError("Illegal constructor");
            }
            signalState.set(this, {
                aborted: false,
                reason: undefined,
                timer: undefined,
                onabort: null,
                onabortHandler: null,
                algorithms: [],
            });
        }

        get aborted() {
            const state = signalState.get(this);
            return state !== undefined && state.aborted === true;
        }

        get reason() {
            const state = signalState.get(this);
            if (state === undefined || state.aborted !== true) {
                return undefined;
            }
            return state.reason;
        }

        get onabort() {
            const state = signalState.get(this);
            if (state === undefined || state.onabort === null || state.onabort === undefined) {
                return null;
            }
            return state.onabort;
        }

        set onabort(value) {
            const state = signalState.get(this);
            if (state === undefined) {
                return;
            }
            // The IDL handler is its own listener. Clearing it must not remove
            // a distinct addEventListener registration of the same function.
            if (state.onabortHandler !== null) {
                this.removeEventListener("abort", state.onabortHandler);
                state.onabortHandler = null;
            }
            if (typeof value !== "function") {
                state.onabort = null;
                return;
            }
            state.onabort = value;
            const signal = this;
            const handler = function onabortAttribute(event) {
                const current = signalState.get(signal);
                const fn = current === undefined ? null : current.onabort;
                if (typeof fn === "function") {
                    fn.call(signal, event);
                }
            };
            state.onabortHandler = handler;
            this.addEventListener("abort", handler);
        }

        throwIfAborted() {
            const state = signalState.get(this);
            if (state !== undefined && state.aborted) {
                throw state.reason;
            }
        }

        static abort(reason) {
            const signal = new AbortSignal(kAbortConstruct);
            markAborted(
                signal,
                abortReason(reason, "AbortError", "This operation was aborted"),
            );
            return signal;
        }

        static timeout(ms) {
            const delay = Number(ms);
            if (!Number.isFinite(delay) || delay < 0) {
                throw new TypeError("AbortSignal.timeout milliseconds must be a finite number >= 0");
            }
            if (typeof timerSetTimeout !== "function") {
                throw new TypeError("AbortSignal.timeout requires timers");
            }
            const signal = new AbortSignal(kAbortConstruct);
            const state = signalState.get(signal);
            const handle = timerSetTimeout(function onTimeout() {
                markAborted(
                    signal,
                    new DomExceptionCtor(
                        "The operation was aborted due to timeout",
                        "TimeoutError",
                    ),
                );
            }, delay);
            state.timer = handle;
            if (handle !== null && handle !== undefined && typeof handle.unref === "function") {
                handle.unref();
            }
            return signal;
        }

        static any(signals) {
            if (signals === null || signals === undefined || typeof signals[Symbol.iterator] !== "function") {
                throw new TypeError("AbortSignal.any signals must be iterable");
            }
            const list = [];
            for (const signal of signals) {
                if (!(signal instanceof AbortSignal)) {
                    throw new TypeError("AbortSignal.any signals must contain AbortSignal objects");
                }
                if (signal.aborted) {
                    return AbortSignal.abort(signal.reason);
                }
                list.push(signal);
            }
            const combined = new AbortSignal(kAbortConstruct);
            if (list.length === 0) {
                return combined;
            }
            const follows = [];
            for (let i = 0; i < list.length; i++) {
                const source = list[i];
                const follow = function followSource() {
                    markAborted(combined, source.reason);
                };
                addAbortAlgorithm(source, follow);
                follows.push({ source: source, follow: follow });
            }
            addAbortAlgorithm(combined, function cleanupFollows() {
                for (let i = 0; i < follows.length; i++) {
                    removeAbortAlgorithm(follows[i].source, follows[i].follow);
                }
            });
            return combined;
        }
    }

    class AbortController {
        constructor() {
            if (new.target === undefined) {
                throw new TypeError("AbortController constructor requires 'new'");
            }
            const signal = new AbortSignal(kAbortConstruct);
            Object.defineProperty(this, "signal", {
                value: signal,
                writable: false,
                configurable: false,
                enumerable: true,
            });
        }

        abort(reason) {
            markAborted(
                this.signal,
                reason === undefined
                    ? new DomExceptionCtor("This operation was aborted", "AbortError")
                    : reason,
            );
        }
    }

    defineGlobal("Event", Event, false);
    defineGlobal("CustomEvent", CustomEvent, false);
    defineGlobal("EventTarget", EventTarget, false);
    defineGlobal("AbortSignal", AbortSignal, false);
    defineGlobal("AbortController", AbortController, false);

    const STRUCTURED_CLONE_MAX_DEPTH = 100;
    const STRUCTURED_CLONE_MAX_NODES = 65536;
    const STRUCTURED_CLONE_MAX_BYTES = 64 * 1024 * 1024;
    // Capture primordials at install time so a later monkey-patch of
    // Map/Set.forEach, Object.keys, or ArrayBuffer.transfer cannot hijack cloning.
    const mapForEach = Function.prototype.call.bind(Map.prototype.forEach);
    const setForEach = Function.prototype.call.bind(Set.prototype.forEach);
    const objectKeys = Object.keys;
    const reflectOwnKeys = Reflect.ownKeys;
    const defineProperty = Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const arrayBufferTransfer = typeof ArrayBuffer === "function"
        && typeof ArrayBuffer.prototype.transfer === "function"
        ? Function.prototype.call.bind(ArrayBuffer.prototype.transfer)
        : null;
    const TYPED_ARRAY_CTORS = [
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "Int16Array",
        "Uint16Array",
        "Int32Array",
        "Uint32Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
    ];

    function dataCloneError(message) {
        const err = new DomExceptionCtor(message, "DataCloneError");
        if (typeof err.code !== "number") {
            try {
                Object.defineProperty(err, "code", { value: 25, configurable: true });
            } catch (_ignored) {
                err.code = 25;
            }
        }
        return err;
    }

    function isTypedArrayView(value) {
        if (value === null || typeof value !== "object") return false;
        const tag = Object.prototype.toString.call(value);
        for (let i = 0; i < TYPED_ARRAY_CTORS.length; i++) {
            if (tag === "[object " + TYPED_ARRAY_CTORS[i] + "]") return true;
        }
        return false;
    }

    function chargeNode(budget) {
        budget.nodes += 1;
        if (budget.nodes > STRUCTURED_CLONE_MAX_NODES) {
            throw dataCloneError("structuredClone exceeded maximum object count");
        }
    }

    function chargeBytes(budget, n) {
        const size = typeof n === "number" && n > 0 ? n : 0;
        budget.bytes += size;
        if (budget.bytes > STRUCTURED_CLONE_MAX_BYTES) {
            throw new RangeError("structuredClone exceeded maximum cloned size");
        }
    }

    function isDetachedBuffer(buf) {
        if (buf && buf.detached === true) return true;
        try {
            new Uint8Array(buf, 0, 0);
            return false;
        } catch (_err) {
            return true;
        }
    }

    function defineData(target, key, value) {
        defineProperty(target, key, {
            value: value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    function cloneBufferView(value) {
        const Ctor = value.constructor;
        const copy = new Uint8Array(value.byteLength);
        copy.set(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
        if (typeof Ctor === "function") {
            try {
                return new Ctor(copy.buffer, copy.byteOffset, value.length);
            } catch (_ignored) {
                return new Uint8Array(copy);
            }
        }
        return new Uint8Array(copy);
    }

    function makePlaceholder(kind, source, extra) {
        const placeholder = Object.create(null);
        placeholder.kind = kind;
        placeholder.source = source;
        if (extra) {
            placeholder.ctor = extra.ctor;
            placeholder.offset = extra.offset;
            placeholder.length = extra.length;
        }
        return placeholder;
    }

    function structuredCloneValue(value, seen, depth, transferSet, placeholders, budget) {
        if (depth > STRUCTURED_CLONE_MAX_DEPTH) {
            throw dataCloneError("structuredClone exceeded maximum depth");
        }
        if (value === null || value === undefined) return value;
        const t = typeof value;
        if (t === "boolean" || t === "number" || t === "string" || t === "bigint") return value;
        if (t === "function" || t === "symbol") {
            throw dataCloneError("structuredClone cannot clone " + t);
        }
        if (t !== "object") {
            throw dataCloneError("structuredClone cannot clone " + t);
        }
        if (seen.has(value)) return seen.get(value);

        if (typeof ArrayBuffer === "function" && value instanceof ArrayBuffer) {
            chargeNode(budget);
            chargeBytes(budget, value.byteLength);
            if (transferSet.has(value)) {
                const placeholder = makePlaceholder("buffer", value);
                placeholders.add(placeholder);
                seen.set(value, placeholder);
                return placeholder;
            }
            const copy = value.slice(0);
            seen.set(value, copy);
            return copy;
        }
        if (typeof SharedArrayBuffer === "function" && value instanceof SharedArrayBuffer) {
            throw dataCloneError("SharedArrayBuffer cannot be cloned");
        }
        if (value instanceof Date) {
            chargeNode(budget);
            const copy = new Date(value.getTime());
            seen.set(value, copy);
            return copy;
        }
        if (value instanceof RegExp) {
            chargeNode(budget);
            const copy = new RegExp(value.source, value.flags);
            copy.lastIndex = value.lastIndex;
            seen.set(value, copy);
            return copy;
        }
        if (typeof Blob === "function" && value instanceof Blob) {
            chargeNode(budget);
            chargeBytes(budget, value.size);
            const copy = value.slice(0, value.size, value.type);
            seen.set(value, copy);
            return copy;
        }
        if (typeof DomExceptionCtor === "function" && value instanceof DomExceptionCtor) {
            chargeNode(budget);
            const copy = new DomExceptionCtor(value.message, value.name);
            seen.set(value, copy);
            return copy;
        }
        if (value instanceof Error) {
            chargeNode(budget);
            const copy = new value.constructor(value.message);
            copy.name = value.name;
            if (value.code !== undefined) copy.code = value.code;
            seen.set(value, copy);
            return copy;
        }
        if (typeof DataView === "function" && value instanceof DataView) {
            chargeNode(budget);
            chargeBytes(budget, value.byteLength);
            if (transferSet.has(value.buffer)) {
                const placeholder = makePlaceholder("dataview", value.buffer, {
                    offset: value.byteOffset,
                    length: value.byteLength,
                });
                placeholders.add(placeholder);
                seen.set(value, placeholder);
                return placeholder;
            }
            const bytes = new Uint8Array(value.byteLength);
            bytes.set(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
            const copy = new DataView(bytes.buffer);
            seen.set(value, copy);
            return copy;
        }
        const bufferCtor = globalThis.Buffer;
        if (typeof bufferCtor === "function" && value instanceof bufferCtor) {
            chargeNode(budget);
            chargeBytes(budget, value.byteLength);
            if (value.buffer && transferSet.has(value.buffer)) {
                const placeholder = makePlaceholder("buffer-view", value.buffer, {
                    ctor: bufferCtor,
                    offset: value.byteOffset,
                    length: value.length,
                });
                placeholders.add(placeholder);
                seen.set(value, placeholder);
                return placeholder;
            }
            const copy = bufferCtor.from(value);
            seen.set(value, copy);
            return copy;
        }
        if (isTypedArrayView(value)) {
            chargeNode(budget);
            chargeBytes(budget, value.byteLength);
            if (value.buffer && transferSet.has(value.buffer)) {
                const placeholder = makePlaceholder("typed", value.buffer, {
                    ctor: value.constructor,
                    offset: value.byteOffset,
                    length: value.length,
                });
                placeholders.add(placeholder);
                seen.set(value, placeholder);
                return placeholder;
            }
            const copy = cloneBufferView(value);
            seen.set(value, copy);
            return copy;
        }
        if (value instanceof Map) {
            chargeNode(budget);
            const copy = new Map();
            seen.set(value, copy);
            mapForEach(value, (entryValue, entryKey) => {
                copy.set(
                    structuredCloneValue(entryKey, seen, depth + 1, transferSet, placeholders, budget),
                    structuredCloneValue(entryValue, seen, depth + 1, transferSet, placeholders, budget),
                );
            });
            return copy;
        }
        if (value instanceof Set) {
            chargeNode(budget);
            const copy = new Set();
            seen.set(value, copy);
            setForEach(value, (entry) => {
                copy.add(structuredCloneValue(entry, seen, depth + 1, transferSet, placeholders, budget));
            });
            return copy;
        }
        if (typeof WeakMap === "function" && value instanceof WeakMap) {
            throw dataCloneError("WeakMap cannot be cloned");
        }
        if (typeof WeakSet === "function" && value instanceof WeakSet) {
            throw dataCloneError("WeakSet cannot be cloned");
        }
        if (Array.isArray(value)) {
            chargeNode(budget);
            const copy = new Array(value.length);
            seen.set(value, copy);
            for (let i = 0; i < value.length; i++) {
                if (i in value) {
                    copy[i] = structuredCloneValue(value[i], seen, depth + 1, transferSet, placeholders, budget);
                }
            }
            return copy;
        }
        const proto = Object.getPrototypeOf(value);
        if (proto !== Object.prototype && proto !== null) {
            throw dataCloneError("structuredClone cannot clone this object");
        }
        chargeNode(budget);
        const copy = {};
        seen.set(value, copy);
        // Own enumerable "__proto__" must stay a data property. Assignment would
        // invoke Object.prototype's setter and change the clone's prototype.
        // Enumerate with the captured Reflect.ownKeys so a replaced Object.keys
        // cannot hide or inject keys.
        const own = reflectOwnKeys(value);
        for (let i = 0; i < own.length; i++) {
            const key = own[i];
            if (typeof key !== "string") continue;
            const desc = getOwnPropertyDescriptor(value, key);
            if (!desc || desc.enumerable === false) continue;
            defineData(
                copy,
                key,
                structuredCloneValue(value[key], seen, depth + 1, transferSet, placeholders, budget),
            );
        }
        return copy;
    }

    function validateTransferList(options) {
        const transferSet = new Set();
        if (options === undefined || options === null) return transferSet;
        if (typeof options !== "object") {
            throw new TypeError("options must be an object");
        }
        if (!hasOwn.call(options, "transfer") || options.transfer === undefined) return transferSet;
        const list = options.transfer;
        if (list === null || typeof list[Symbol.iterator] !== "function") {
            throw dataCloneError("options.transfer must be an iterable of ArrayBuffer");
        }
        let sawItem = false;
        for (const item of list) {
            sawItem = true;
            if (!arrayBufferTransfer) {
                throw dataCloneError("ArrayBuffer.prototype.transfer is not available");
            }
            if (typeof ArrayBuffer !== "function" || !(item instanceof ArrayBuffer)) {
                throw dataCloneError("options.transfer contains a non-ArrayBuffer");
            }
            if (isDetachedBuffer(item)) {
                throw dataCloneError("options.transfer contains a detached ArrayBuffer");
            }
            if (transferSet.has(item)) {
                throw dataCloneError("options.transfer contains a duplicate ArrayBuffer");
            }
            transferSet.add(item);
        }
        if (sawItem && !arrayBufferTransfer) {
            throw dataCloneError("ArrayBuffer.prototype.transfer is not available");
        }
        return transferSet;
    }

    function materializePlaceholder(placeholder, moved) {
        if (placeholder.kind === "buffer") return moved;
        if (placeholder.kind === "dataview") {
            return new DataView(moved, placeholder.offset, placeholder.length);
        }
        const Ctor = placeholder.ctor;
        if (typeof Ctor === "function") {
            try {
                return new Ctor(moved, placeholder.offset, placeholder.length);
            } catch (_ignored) {
                if (placeholder.kind === "buffer-view" && typeof Ctor.from === "function") {
                    return Ctor.from(new Uint8Array(moved, placeholder.offset, placeholder.length));
                }
            }
        }
        return new Uint8Array(moved, placeholder.offset, placeholder.length);
    }

    function rewritePlaceholders(value, placeholders, movedBySource, seen) {
        if (value === null || value === undefined || typeof value !== "object") return value;
        if (placeholders.has(value)) {
            const moved = movedBySource.get(value.source);
            return materializePlaceholder(value, moved);
        }
        if (seen.has(value)) return value;
        seen.add(value);
        if (value instanceof Map) {
            const entries = [];
            mapForEach(value, (entryValue, entryKey) => {
                entries.push([entryKey, entryValue]);
            });
            value.clear();
            for (let i = 0; i < entries.length; i++) {
                value.set(
                    rewritePlaceholders(entries[i][0], placeholders, movedBySource, seen),
                    rewritePlaceholders(entries[i][1], placeholders, movedBySource, seen),
                );
            }
            return value;
        }
        if (value instanceof Set) {
            const entries = [];
            setForEach(value, (entry) => {
                entries.push(entry);
            });
            value.clear();
            for (let i = 0; i < entries.length; i++) {
                value.add(rewritePlaceholders(entries[i], placeholders, movedBySource, seen));
            }
            return value;
        }
        if (Array.isArray(value)) {
            for (let i = 0; i < value.length; i++) {
                if (i in value) {
                    value[i] = rewritePlaceholders(value[i], placeholders, movedBySource, seen);
                }
            }
            return value;
        }
        if (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null) {
            const keys = objectKeys(value);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const desc = getOwnPropertyDescriptor(value, key);
                if (!desc || !hasOwn.call(desc, "value")) continue;
                defineData(value, key, rewritePlaceholders(desc.value, placeholders, movedBySource, seen));
            }
        }
        return value;
    }

    function commitTransfers(transferSet, placeholders, cloned) {
        const movedBySource = new Map();
        transferSet.forEach((buf) => {
            movedBySource.set(buf, arrayBufferTransfer(buf));
        });
        return rewritePlaceholders(cloned, placeholders, movedBySource, new Set());
    }

    function structuredClone(value, options) {
        // Validate the transfer list first. Detach only after the clone succeeds,
        // so a DataCloneError leaves every source buffer intact.
        const transferSet = validateTransferList(options);
        const placeholders = new Set();
        const budget = { nodes: 0, bytes: 0 };
        const cloned = structuredCloneValue(value, new Map(), 0, transferSet, placeholders, budget);
        if (transferSet.size === 0) return cloned;
        return commitTransfers(transferSet, placeholders, cloned);
    }

    defineGlobal("structuredClone", structuredClone, true);
}
