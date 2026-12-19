function installWebGlobals(nodeModules) {
    "use strict";

    // Default Web / WinterCG globals. Evaluated whenever `node-compat` is
    // enabled (including in node:worker_threads workers). Node-specific globals
    // stay strictly separated in `installNodeGlobals`.
    // The call site invokes it as a parenthesized function expression so the
    // declaration is not a discarded arrow (CodeQL js/useless-expression, #514).

    const MAX_LISTENERS = 1024;
    const MAX_EVENT_TYPE_LENGTH = 1024;
    const hasOwn = Object.prototype.hasOwnProperty;
    const defineProperty = Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const objectKeys = Object.keys;
    const reflectOwnKeys = Reflect.ownKeys;
    const stringCoerce = String;
    const makeWeakMap = WeakMap;
    const makeMap = Map;
    const makeSet = Set;
    // Captured before guest code can replace WeakMap.prototype. Later calls go
    // through this bootstrap `Function.prototype.call`, so `controller.abort()`
    // still records state and delivers the abort event after those methods are
    // poisoned.
    const fnCall = Function.prototype.call;
    const reflectApply = Reflect.apply;
    const weakMapGet = fnCall.bind(WeakMap.prototype.get);
    const weakMapSet = fnCall.bind(WeakMap.prototype.set);
    const weakMapHas = fnCall.bind(WeakMap.prototype.has);
    const mapGet = Function.prototype.call.bind(Map.prototype.get);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapHas = Function.prototype.call.bind(Map.prototype.has);
    const mapDelete = Function.prototype.call.bind(Map.prototype.delete);
    const mapClear = Function.prototype.call.bind(Map.prototype.clear);
    const mapForEach = Function.prototype.call.bind(Map.prototype.forEach);
    const setAdd = Function.prototype.call.bind(Set.prototype.add);
    const setHas = Function.prototype.call.bind(Set.prototype.has);
    const setDelete = Function.prototype.call.bind(Set.prototype.delete);
    const setClear = Function.prototype.call.bind(Set.prototype.clear);
    const setForEach = Function.prototype.call.bind(Set.prototype.forEach);
    const setSize = Function.prototype.call.bind(getOwnPropertyDescriptor(Set.prototype, "size").get);
    // Boot-captured intrinsics for the `MessageEvent` constructor: the
    // constructor runs long after installation, so live `Object.freeze` /
    // `Symbol.iterator` lookups could be hijacked by guest code.
    const bootObjectFreeze = Object.freeze;
    const bootSymbolIterator = Symbol.iterator;
    const bootSymbolToStringTag = Symbol.toStringTag;
    const bootErrorPrototype = Error.prototype;
    const bootIsPrototypeOf = fnCall.bind(Object.prototype.isPrototypeOf);
    const bootMathTrunc = Math.trunc;
    const bootBooleanCtor = Boolean;
    // Boot-captured console for the non-recursive `reportError`
    // fallback: the console object (and its initial `error` fn) are
    // captured at install time, before guest code can replace the
    // `console` global, so nested reports still reach a real sink.
    let bootConsoleObject = null;
    let bootConsoleErrorFn = null;
    try {
        const con = globalThis.console;
        if (con !== null && con !== undefined && (typeof con === "object" || typeof con === "function")) {
            bootConsoleObject = con;
            if (typeof con.error === "function") {
                bootConsoleErrorFn = con.error;
            }
        }
    } catch (_err) {
        bootConsoleObject = null;
        bootConsoleErrorFn = null;
    }

    function defineData(target, key, value) {
        // Null-prototype descriptor literal: a polluted
        // `Object.prototype` carrying `get`/`set` must not make this
        // data descriptor look like an accessor descriptor to
        // `defineProperty`, and a guest-mutated `Object.create` must
        // never break listener registration (this helper backs
        // `AbortSignal`/`EventTarget` bookkeeping). An object literal
        // with `__proto__: null` needs no `Object.create` call at all.
        const desc = {
            __proto__: null,
            value: value,
            writable: true,
            enumerable: true,
            configurable: true,
        };
        defineProperty(target, key, desc);
    }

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

    function installExport(mod, name, enumerable) {
        defineGlobal(name, readExport(mod, name), enumerable);
    }

    const webBag = readModule("__vaelWebGlobals");
    // Host-supplied `navigator` metadata and the private `node:process`
    // object (for `reportError` uncaught-exception routing when the
    // opt-in `process` global is absent). Read only through the frozen
    // private bag handed to this installer by the host, never through a
    // mutable global.
    const navigatorUserAgentBag = readExport(webBag, "navigatorUserAgent");
    const navigatorConcurrencyBag = readExport(webBag, "navigatorHardwareConcurrency");
    const reportProcessBag = readExport(webBag, "nodeProcess");

    const bufferMod = readModule("node:buffer");
    const bufferCtor = readExport(bufferMod, "Buffer");
    installExport(bufferMod, "Blob", false);
    installExport(bufferMod, "atob", true);
    installExport(bufferMod, "btoa", true);

    const fileCtor = readExport(webBag, "File");
    const getBlobState = readExport(webBag, "getBlobState");
    const getFileState = readExport(webBag, "getFileState");
    const createBlobFromPrivateBytes = readExport(webBag, "createBlobFromPrivateBytes");
    const createFileFromPrivateBytes = readExport(webBag, "createFileFromPrivateBytes");
    defineGlobal("File", fileCtor, false);
    defineGlobal("FormData", readExport(webBag, "FormData"), false);
    defineGlobal("Headers", readExport(webBag, "Headers"), false);
    defineGlobal("Request", readExport(webBag, "Request"), false);
    defineGlobal("Response", readExport(webBag, "Response"), false);
    // Private `vael:http` body inspection: the helper stays ONLY on
    // the private non-global `__vaelWebGlobals` bag above (handed to
    // this installer by the host, never placed on `globalThis`). It
    // is handed to the V8 bootstrap's private slot through the
    // temporary `__vaelHttpInspectSink` setter the vael.js shim
    // installs for bootstrap only (deleted before user code runs;
    // absent in Lite and in the fs fallback namespace, where
    // `vael:http` does not exist). It is NEVER defined as
    // the legacy global inspect carrier at any point.
    const inspectWebResponseBody = readExport(webBag, "inspectWebResponseBody");
    if (typeof inspectWebResponseBody === "function") {
        try {
            const sink = globalThis.__vaelHttpInspectSink;
            if (typeof sink === "function") sink(inspectWebResponseBody);
        } catch (_err) {
            // A hostile/broken sink must not abort global installation.
        }
    }
    defineGlobal("fetch", readExport(webBag, "fetch"), true);
    defineGlobal("MessageChannel", readExport(webBag, "MessageChannel"), false);
    defineGlobal("MessagePort", readExport(webBag, "MessagePort"), false);
    defineGlobal("BroadcastChannel", readExport(webBag, "BroadcastChannel"), false);
    // Private port-brand callback exposed from `channels.js` on the
    // private web bag: the `MessageEvent` constructor validates `source`
    // and every entry of `ports` through it (a WeakMap brand check),
    // never through `instanceof` / `Symbol.hasInstance`, which guest code
    // could forge. May be undefined when the host provides no worker
    // port implementation (private fs-fallback bags); validation then
    // degrades to accepting any non-null value rather than failing.
    const messagePortBrand = readExport(webBag, "isMessagePortBrand");
    // Private one-time sink handed to `channels.js` through the same
    // bag: the boot-captured `MessageEvent` constructor below is stored
    // here exactly once so port/broadcast delivery can construct events
    // without ever reading the mutable `globalThis.MessageEvent`.
    const messageEventHolder = readExport(webBag, "messageEventHolder");

    // NTIM-01/NPERF-02: the embedder blocklist must also remove globals
    // backed by blocked modules. When the bootstrap object carries the
    // blocklist-aware `__vaelGetBuiltin`, resolve `node:timers` and
    // `node:perf_hooks` through it instead of the raw module map —
    // blocking `node:timers` (which also blocks `node:timers/promises`)
    // must not leak `globalThis.setTimeout`/`setInterval`.
    const getBuiltinForGlobals = readModule("__vaelGetBuiltin");
    let timersMod = readModule("node:timers");
    if (typeof getBuiltinForGlobals === "function") {
        timersMod = getBuiltinForGlobals("node:timers") ?? undefined;
    }
    const timerSetTimeout = readExport(timersMod, "setTimeout");
    const timerClearTimeout = readExport(timersMod, "clearTimeout");
    installExport(timersMod, "setTimeout", true);
    installExport(timersMod, "clearTimeout", true);
    installExport(timersMod, "setInterval", true);
    installExport(timersMod, "clearInterval", true);

    let perfMod = readModule("node:perf_hooks");
    if (typeof getBuiltinForGlobals === "function") {
        perfMod = getBuiltinForGlobals("node:perf_hooks") ?? undefined;
    }
    defineReplaceable("performance", readExport(perfMod, "performance"), true);
    installExport(perfMod, "Performance", false);
    installExport(perfMod, "PerformanceEntry", false);
    installExport(perfMod, "PerformanceMark", false);
    installExport(perfMod, "PerformanceMeasure", false);
    installExport(perfMod, "PerformanceObserver", false);
    installExport(perfMod, "PerformanceObserverEntryList", false);
    installExport(perfMod, "PerformanceResourceTiming", false);

    const streamWebMod = readModule("node:stream/web");
    installExport(streamWebMod, "ReadableStream", false);
    installExport(streamWebMod, "ReadableStreamBYOBRequest", false);
    installExport(streamWebMod, "ReadableStreamDefaultController", false);
    installExport(streamWebMod, "ReadableStreamDefaultReader", false);
    installExport(streamWebMod, "WritableStream", false);
    installExport(streamWebMod, "WritableStreamDefaultController", false);
    installExport(streamWebMod, "WritableStreamDefaultWriter", false);
    installExport(streamWebMod, "TransformStream", false);
    installExport(streamWebMod, "TransformStreamDefaultController", false);
    installExport(streamWebMod, "TextEncoderStream", false);
    installExport(streamWebMod, "TextDecoderStream", false);
    installExport(streamWebMod, "CompressionStream", false);
    installExport(streamWebMod, "DecompressionStream", false);
    installExport(streamWebMod, "ByteLengthQueuingStrategy", false);
    installExport(streamWebMod, "CountQueuingStrategy", false);
    // `URLPattern` is natively installed by the web-platform layer (like
    // the WHATWG URL constructors); re-exporting the `node:url` binding
    // here keeps the node-compat tier's global identical to the module.
    installExport(readModule("node:url"), "URLPattern", false);

    if (typeof globalThis.queueMicrotask !== "function") {
        defineGlobal(
            "queueMicrotask",
            function queueMicrotask(callback) {
                if (typeof callback !== "function") {
                    throw new TypeError("Argument 1 is not callable.");
                }
                Promise.resolve().then(callback);
            },
            true,
        );
    }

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
                const msg = message === undefined ? "" : stringCoerce(message);
                const errName = name === undefined || name === "" ? "Error" : stringCoerce(name);
                super(msg);
                defineData(this, "name", errName);
                defineProperty(this, "code", {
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
    const bindDOMException = readExport(webBag, "bindDOMException");
    if (typeof bindDOMException === "function") bindDOMException(DomExceptionCtor);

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

    const eventState = new makeWeakMap();

    function eventRecord(event) {
        let record = weakMapHas(eventState, event) === true ? weakMapGet(eventState, event) : undefined;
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
            weakMapSet(eventState, event, record);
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

    // WHATWG `ErrorEvent` / `CloseEvent`: Web IDL dictionary conversion
    // reads every member (including the inherited `EventInit` flags)
    // exactly once, by ordinary property lookup, BEFORE `super` runs, so
    // a throwing getter cannot leave a half-initialised event reachable
    // and a TOCTOU getter cannot smuggle a second value through. State
    // lives in a WeakMap behind readonly prototype getters, matching
    // `MessageEvent` below.
    function webIdlDictionary(init, name) {
        // An omitted dictionary is a null-prototype record: member
        // reads must never consult a (possibly polluted)
        // `Object.prototype`, so `new ErrorEvent("error")` ignores
        // planted `message`/`code`/flag fields. A provided init is
        // read by ordinary lookup, exactly once per member.
        const opts = init === null || init === undefined ? { __proto__: null } : init;
        if (typeof opts !== "object" && typeof opts !== "function") {
            throw new TypeError(name + " init must be an object");
        }
        return opts;
    }

    function webIdlStringField(value, field, name) {
        if (value === undefined) {
            return "";
        }
        if (typeof value === "symbol") {
            throw new TypeError(name + "." + field + " must be a string");
        }
        return stringCoerce(value);
    }

    function webIdlUnsignedField(value, modulus) {
        // Web IDL unsigned conversions reject BigInt instead of
        // silently coercing it through `Number(...)`. Unary `+value`
        // runs ECMAScript `ToNumber`: it throws `TypeError` for a
        // primitive BigInt, a boxed `Object(1n)`, and an object whose
        // `Symbol.toPrimitive` returns a BigInt — all of which the
        // `Number(...)` constructor would accept. (Web IDL requires
        // the `ToNumber` path here, not the `Number` constructor.)
        const n = +value;
        if (n !== n || n === Infinity || n === -Infinity) {
            return 0;
        }
        let result = bootMathTrunc(n) % modulus;
        if (result < 0) {
            result += modulus;
        }
        return result === 0 ? 0 : result;
    }

    function readEventInitFlags(opts) {
        return {
            __proto__: null,
            bubbles: bootBooleanCtor(opts.bubbles),
            cancelable: bootBooleanCtor(opts.cancelable),
            composed: bootBooleanCtor(opts.composed),
        };
    }

    const errorEventState = new makeWeakMap();

    function errorEventRecord(event) {
        const record = weakMapHas(errorEventState, event) === true
            ? weakMapGet(errorEventState, event)
            : undefined;
        if (record === undefined) {
            throw new TypeError("Illegal invocation: object is not an ErrorEvent");
        }
        return record;
    }

    class ErrorEvent extends Event {
        constructor(type, init) {
            if (new.target === undefined) {
                throw new TypeError("ErrorEvent constructor requires 'new'");
            }
            if (arguments.length < 1) {
                throw new TypeError("ErrorEvent constructor: 1 argument required, but only 0 present");
            }
            const opts = webIdlDictionary(init, "ErrorEventInit");
            // Web IDL reads dictionary members in lexicographic
            // order per inheritance level: base `EventInit` flags
            // first (`bubbles`, `cancelable`, `composed`), then
            // `ErrorEventInit` (`colno`, `error`, `filename`,
            // `lineno`, `message`). The already-read flags are
            // passed to `super`, never re-read from `opts`.
            const flags = readEventInitFlags(opts);
            const rawColno = opts.colno;
            const colno = rawColno === undefined ? 0 : webIdlUnsignedField(rawColno, 4294967296);
            const rawError = opts.error;
            const error = rawError === undefined ? null : rawError;
            const filename = webIdlStringField(opts.filename, "filename", "ErrorEventInit");
            const rawLineno = opts.lineno;
            const lineno = rawLineno === undefined ? 0 : webIdlUnsignedField(rawLineno, 4294967296);
            const message = webIdlStringField(opts.message, "message", "ErrorEventInit");
            super(type, flags);
            weakMapSet(errorEventState, this, {
                __proto__: null,
                message: message,
                filename: filename,
                lineno: lineno,
                colno: colno,
                error: error,
            });
        }
    }

    Object.defineProperties(ErrorEvent.prototype, {
        message: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return errorEventRecord(this).message;
            },
        },
        filename: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return errorEventRecord(this).filename;
            },
        },
        lineno: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return errorEventRecord(this).lineno;
            },
        },
        colno: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return errorEventRecord(this).colno;
            },
        },
        error: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return errorEventRecord(this).error;
            },
        },
    });
    defineProperty(ErrorEvent.prototype, bootSymbolToStringTag, {
        __proto__: null,
        value: "ErrorEvent",
        writable: false,
        enumerable: false,
        configurable: true,
    });

    const closeEventState = new makeWeakMap();

    function closeEventRecord(event) {
        const record = weakMapHas(closeEventState, event) === true
            ? weakMapGet(closeEventState, event)
            : undefined;
        if (record === undefined) {
            throw new TypeError("Illegal invocation: object is not a CloseEvent");
        }
        return record;
    }

    class CloseEvent extends Event {
        constructor(type, init) {
            if (new.target === undefined) {
                throw new TypeError("CloseEvent constructor requires 'new'");
            }
            if (arguments.length < 1) {
                throw new TypeError("CloseEvent constructor: 1 argument required, but only 0 present");
            }
            const opts = webIdlDictionary(init, "CloseEventInit");
            // Lexicographic per level: base `EventInit` flags first,
            // then `CloseEventInit` (`code`, `reason`, `wasClean`).
            const flags = readEventInitFlags(opts);
            const rawCode = opts.code;
            const code = rawCode === undefined ? 0 : webIdlUnsignedField(rawCode, 65536);
            const reason = webIdlStringField(opts.reason, "reason", "CloseEventInit");
            const wasClean = bootBooleanCtor(opts.wasClean);
            super(type, flags);
            weakMapSet(closeEventState, this, {
                __proto__: null,
                wasClean: wasClean,
                code: code,
                reason: reason,
            });
        }
    }

    Object.defineProperties(CloseEvent.prototype, {
        wasClean: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return closeEventRecord(this).wasClean;
            },
        },
        code: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return closeEventRecord(this).code;
            },
        },
        reason: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return closeEventRecord(this).reason;
            },
        },
    });
    defineProperty(CloseEvent.prototype, bootSymbolToStringTag, {
        __proto__: null,
        value: "CloseEvent",
        writable: false,
        enumerable: false,
        configurable: true,
    });

    // WHATWG `MessageEvent`: `data`/`origin`/`lastEventId`/`source`/`ports`
    // live in a WeakMap and are exposed through prototype getters (matching
    // Node's descriptors), so a forged receiver cannot mint fields and a
    // polluted prototype cannot plant data on genuine events. `ports` is a
    // frozen copy (capped), `source`/`ports[]` must be genuine
    // `MessagePort`s when a port implementation is installed.
    const MAX_MESSAGE_EVENT_PORTS = 4096;
    const emptyMessagePorts = bootObjectFreeze([]);
    const messageEventState = new makeWeakMap();

    function messageEventStringField(value, name) {
        if (value === undefined) {
            return "";
        }
        if (typeof value === "symbol") {
            throw new TypeError("MessageEventInit." + name + " must be a string");
        }
        return stringCoerce(value);
    }

    function messageEventRecord(event) {
        const record = weakMapHas(messageEventState, event) === true
            ? weakMapGet(messageEventState, event)
            : undefined;
        if (record === undefined) {
            throw new TypeError("Illegal invocation: object is not a MessageEvent");
        }
        return record;
    }

    // Private WeakMap reader handed to `channels.js` through the holder
    // below: returns the genuine `data` without ever invoking a
    // (possibly tampered) prototype getter on the event.
    function readMessageEventData(event) {
        return messageEventRecord(event).data;
    }

    class MessageEvent extends Event {
        constructor(type, init = {}) {
            // Read (and validate) the init dictionary before `super`, so a
            // throwing conversion cannot leave a half-initialised event
            // reachable through a user getter. Dictionary members are
            // read by ordinary property lookup (Web IDL semantics: a
            // member inherited through `Object.create({ data: 42 })`
            // counts), and every member — above all `ports` and
            // `ports[Symbol.iterator]` — is read exactly ONCE, so a
            // getter returning a genuine port first and a forgery second
            // (TOCTOU) cannot smuggle an unvalidated value through.
            const opts = init === null || init === undefined ? {} : init;
            if (typeof opts !== "object" && typeof opts !== "function") {
                throw new TypeError("MessageEvent init must be an object");
            }
            const rawData = opts.data;
            const data = rawData === undefined ? null : rawData;
            const origin = messageEventStringField(opts.origin, "origin");
            const lastEventId = messageEventStringField(opts.lastEventId, "lastEventId");
            let source = opts.source;
            if (source === undefined) {
                source = null;
            }
            if (
                source !== null
                && typeof messagePortBrand === "function"
                && !messagePortBrand(source)
            ) {
                throw new TypeError("MessageEventInit.source must be a MessagePort");
            }
            let ports = emptyMessagePorts;
            const rawPorts = opts.ports;
            if (rawPorts !== undefined) {
                const collected = [];
                let iterator = null;
                try {
                    // Web IDL sequence conversion always drives the
                    // iterator — including for Arrays, whose custom
                    // `[Symbol.iterator]` must not be short-circuited
                    // by an `Array.isArray` fast path (Sec L4).
                    if (
                        rawPorts !== null
                        && (typeof rawPorts === "object" || typeof rawPorts === "function")
                    ) {
                        const iteratorMethod = rawPorts[bootSymbolIterator];
                        if (typeof iteratorMethod !== "function") {
                            throw new TypeError("MessageEventInit.ports must be a sequence of MessagePorts");
                        }
                        iterator = reflectApply(iteratorMethod, rawPorts, []);
                        if (iterator === null || (typeof iterator !== "object" && typeof iterator !== "function")) {
                            throw new TypeError("MessageEventInit.ports must be a sequence of MessagePorts");
                        }
                        const nextMethod = iterator.next;
                        if (typeof nextMethod !== "function") {
                            throw new TypeError("MessageEventInit.ports must be a sequence of MessagePorts");
                        }
                        for (;;) {
                            const step = reflectApply(nextMethod, iterator, []);
                            if (step === null || (typeof step !== "object" && typeof step !== "function")) {
                                throw new TypeError("MessageEventInit.ports iterator result must be an object");
                            }
                            if (step.done) {
                                break;
                            }
                            if (collected.length >= MAX_MESSAGE_EVENT_PORTS) {
                                throw new TypeError("MessageEventInit.ports exceeds the maximum port count");
                            }
                            defineData(collected, collected.length, step.value);
                        }
                    } else {
                        throw new TypeError("MessageEventInit.ports must be a sequence of MessagePorts");
                    }
                    for (let i = 0; i < collected.length; i++) {
                        if (
                            typeof messagePortBrand === "function"
                            && !messagePortBrand(collected[i])
                        ) {
                            throw new TypeError("MessageEventInit.ports[" + i + "] must be a MessagePort");
                        }
                    }
                } catch (err) {
                    // Close a half-consumed iterator (spec IteratorClose)
                    // so a cap/validation failure cannot leave user
                    // iterator state dangling.
                    if (iterator !== null) {
                        try {
                            const returnMethod = iterator.return;
                            if (typeof returnMethod === "function") {
                                reflectApply(returnMethod, iterator, []);
                            }
                        } catch (_ignored) {
                            // Closing is best-effort; the original error wins.
                        }
                    }
                    throw err;
                }
                ports = bootObjectFreeze(collected);
            }
            super(type, init);
            weakMapSet(messageEventState, this, {
                data: data,
                origin: origin,
                lastEventId: lastEventId,
                source: source,
                ports: ports,
            });
        }
    }

    Object.defineProperties(MessageEvent.prototype, {
        data: {
            configurable: true,
            enumerable: true,
            get() {
                return messageEventRecord(this).data;
            },
        },
        origin: {
            configurable: true,
            enumerable: true,
            get() {
                return messageEventRecord(this).origin;
            },
        },
        lastEventId: {
            configurable: true,
            enumerable: true,
            get() {
                return messageEventRecord(this).lastEventId;
            },
        },
        source: {
            configurable: true,
            enumerable: true,
            get() {
                return messageEventRecord(this).source;
            },
        },
        ports: {
            configurable: true,
            enumerable: true,
            get() {
                return messageEventRecord(this).ports;
            },
        },
    });

    const listenerState = new makeWeakMap();

    function listenerBucket(target) {
        let bucket = weakMapGet(listenerState, target);
        if (bucket === undefined) {
            bucket = { count: 0, types: new makeMap() };
            weakMapSet(listenerState, target, bucket);
        }
        return bucket;
    }

    function captureFlag(options) {
        if (options === true) {
            return true;
        }
        if (options !== null && typeof options === "object" && hasOwn.call(options, "capture") && options.capture === true) {
            return true;
        }
        return false;
    }

    function onceFlag(options) {
        return options !== null && typeof options === "object" && hasOwn.call(options, "once") && options.once === true;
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
            let list = mapGet(bucket.types, name);
            if (list === undefined) {
                list = [];
                mapSet(bucket.types, name, list);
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
                signal: undefined,
                abortFollow: undefined,
                usedEventFallback: false,
            };
            defineData(list, list.length, entry);
            bucket.count += 1;
            if (signal !== undefined && signal !== null && typeof signal.addEventListener === "function") {
                const target = this;
                const remove = function removeFollowedListener() {
                    target.removeEventListener(name, listener, capture);
                };
                entry.signal = signal;
                entry.abortFollow = remove;
                if (!addAbortAlgorithm(signal, remove)) {
                    entry.usedEventFallback = true;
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
            const bucket = weakMapGet(listenerState, this);
            if (bucket === undefined) {
                return;
            }
            const list = mapGet(bucket.types, name);
            if (list === undefined) {
                return;
            }
            for (let i = 0; i < list.length; i++) {
                const entry = list[i];
                if (entry.listener === listener && entry.capture === capture) {
                    const next = [];
                    for (let j = 0; j < list.length; j++) {
                        if (j !== i) {
                            defineData(next, next.length, list[j]);
                        }
                    }
                    bucket.count -= 1;
                    if (next.length === 0) {
                        mapDelete(bucket.types, name);
                    } else {
                        mapSet(bucket.types, name, next);
                    }
                    if (entry.abortFollow !== undefined && entry.signal !== undefined) {
                        const sig = entry.signal;
                        const fn = entry.abortFollow;
                        const usedFallback = entry.usedEventFallback;
                        entry.signal = undefined;
                        entry.abortFollow = undefined;
                        if (usedFallback) {
                            if (typeof sig.removeEventListener === "function") {
                                sig.removeEventListener("abort", fn, false);
                            }
                        } else {
                            removeAbortAlgorithm(sig, fn);
                        }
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
            const list = mapGet(bucket.types, name);
            const snapshot = [];
            if (list !== undefined) {
                for (let k = 0; k < list.length; k++) {
                    defineData(snapshot, k, list[k]);
                }
            }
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
                    const live = mapGet(bucket.types, name);
                    if (live === undefined) {
                        continue;
                    }
                    let stillLive = false;
                    for (let m = 0; m < live.length; m++) {
                        if (live[m] === entry) {
                            stillLive = true;
                            break;
                        }
                    }
                    if (!stillLive) {
                        continue;
                    }
                    if (entry.once) {
                        this.removeEventListener(name, entry.listener, entry.capture);
                    }
                    try {
                        invokeListener(this, entry.listener, event);
                    } catch (err) {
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

    // Private EventTarget listener reader handed to node:events through
    // the __vaelWebGlobals holder bag (never on EventTarget.prototype and
    // never reachable via Symbol.for). Returns null for non-EventTargets
    // so callers can reject invalid targets.
    function getEventTargetListeners(target, type) {
        if (target === null || (typeof target !== "object" && typeof target !== "function")) {
            return null;
        }
        const bucket = weakMapGet(listenerState, target);
        if (bucket === undefined) return null;
        const name = eventType(type);
        const list = mapGet(bucket.types, name);
        if (list === undefined) return [];
        const out = [];
        for (let i = 0; i < list.length; i++) {
            defineData(out, out.length, list[i].listener);
        }
        return out;
    }
    try {
        const holder = readExport(webBag, "eventTargetListenersHolder");
        if (holder !== null && typeof holder === "object") {
            holder.getEventTargetListeners = getEventTargetListeners;
        }
    } catch {
        // The holder bag is best-effort wiring; events degrade to rejecting
        // EventTarget arguments rather than falling back to a global key.
    }

    const kAbortConstruct = Symbol("vael.abort.signal");
    const signalState = new makeWeakMap();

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

    // Re-entrancy depth for `reportError` (declared below): while an
    // error report is dispatching, listener exceptions raised by that
    // dispatch must not queue a fresh report (which would dispatch
    // again and loop microtasks forever).
    let reportErrorDepth = 0;

    // Non-recursive fallback for errors raised *while* a report is
    // in flight (a nested `reportError(inner)`, or an `error`
    // listener throwing during the outer dispatch): the nested
    // error must not vanish silently, but routing it through
    // `dispatchEvent`/`process.emit` again would recurse. It goes
    // straight to the boot-captured console's `error` fn instead,
    // under a hard depth guard (a hostile `console.error` that
    // re-enters `reportError` bottoms out at the guard), and never
    // throws.
    let reportErrorFallbackDepth = 0;
    const REPORT_ERROR_FALLBACK_MAX_DEPTH = 8;

    function reportErrorFallback(error) {
        if (reportErrorFallbackDepth >= REPORT_ERROR_FALLBACK_MAX_DEPTH) {
            return;
        }
        reportErrorFallbackDepth += 1;
        try {
            const con = bootConsoleObject;
            if (con === null) {
                return;
            }
            let fn = null;
            try {
                const current = con.error;
                if (typeof current === "function") {
                    fn = current;
                }
            } catch (_err) {
                fn = null;
            }
            if (fn === null) {
                fn = bootConsoleErrorFn;
            }
            if (fn !== null) {
                reflectApply(fn, con, [listenerErrorText(error)]);
            }
        } catch (_err) {
            // The fallback sink is best-effort and must never throw.
        } finally {
            reportErrorFallbackDepth -= 1;
        }
    }

    function reportListenerException(error) {
        if (reportErrorDepth > 0) {
            reportErrorFallback(error);
            return;
        }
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
        const state = weakMapGet(signalState, signal);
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
        setAdd(state.algorithms, algorithm);
        return true;
    }

    function removeAbortAlgorithm(signal, algorithm) {
        const state = weakMapGet(signalState, signal);
        if (state === undefined) {
            return;
        }
        setDelete(state.algorithms, algorithm);
    }

    function markAborted(signal, reason) {
        const state = weakMapGet(signalState, signal);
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
        state.algorithms = new makeSet();
        setForEach(algorithms, (algorithm) => {
            try {
                algorithm();
            } catch (err) {
                reportListenerException(err);
            }
        });
        setClear(algorithms);
        signal.dispatchEvent(new Event("abort"));
    }

    class AbortSignal extends EventTarget {
        constructor(token) {
            super();
            if (token !== kAbortConstruct) {
                throw new TypeError("Illegal constructor");
            }
            weakMapSet(signalState, this, {
                aborted: false,
                reason: undefined,
                timer: undefined,
                onabort: null,
                onabortHandler: null,
                algorithms: new makeSet(),
            });
        }

        get aborted() {
            const state = weakMapGet(signalState, this);
            return state !== undefined && state.aborted === true;
        }

        get reason() {
            const state = weakMapGet(signalState, this);
            if (state === undefined || state.aborted !== true) {
                return undefined;
            }
            return state.reason;
        }

        get onabort() {
            const state = weakMapGet(signalState, this);
            if (state === undefined || state.onabort === null || state.onabort === undefined) {
                return null;
            }
            return state.onabort;
        }

        set onabort(value) {
            const state = weakMapGet(signalState, this);
            if (state === undefined) {
                return;
            }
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
                const current = weakMapGet(signalState, signal);
                const fn = current === undefined ? null : current.onabort;
                if (typeof fn === "function") {
                    fn.call(signal, event);
                }
            };
            state.onabortHandler = handler;
            this.addEventListener("abort", handler);
        }

        throwIfAborted() {
            const state = weakMapGet(signalState, this);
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
            const state = weakMapGet(signalState, signal);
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
                defineData(list, list.length, signal);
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
                defineData(follows, follows.length, { source: source, follow: follow });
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

    // WinterTC / Node 26 `Navigator`: a single host-created instance
    // branded through a WeakMap. User code cannot construct it
    // (`Illegal constructor`), and forged receivers
    // (`Object.create(Navigator.prototype)`) fail every getter's brand
    // check. `userAgent` / `hardwareConcurrency` arrive from the host
    // through the private web bag (`navigatorUserAgent` /
    // `navigatorHardwareConcurrency`, sourced from
    // `env!("CARGO_PKG_VERSION")` and `available_parallelism()` in
    // Rust); fallbacks keep private-namespace installs well-formed.
    const navigatorState = new makeWeakMap();
    const navigatorLanguages = bootObjectFreeze(["en-US"]);
    let navigatorUserAgentValue = "VaelJS/0.0.0";
    if (typeof navigatorUserAgentBag === "string" && navigatorUserAgentBag.length > 0) {
        navigatorUserAgentValue = navigatorUserAgentBag;
    } else {
        try {
            const procMod = readModule("node:process");
            const versions = readExport(procMod, "versions");
            const vaelVersion = versions !== null && versions !== undefined && typeof versions === "object"
                ? versions.vaeljs
                : undefined;
            if (typeof vaelVersion === "string" && vaelVersion.length > 0) {
                navigatorUserAgentValue = "VaelJS/" + vaelVersion;
            }
        } catch (_err) {
            // Keep the generic fallback agent.
        }
    }
    let navigatorHardwareConcurrencyValue = 1;
    if (
        typeof navigatorConcurrencyBag === "number" &&
        navigatorConcurrencyBag === navigatorConcurrencyBag &&
        navigatorConcurrencyBag !== Infinity &&
        bootMathTrunc(navigatorConcurrencyBag) === navigatorConcurrencyBag &&
        navigatorConcurrencyBag >= 1
    ) {
        navigatorHardwareConcurrencyValue = navigatorConcurrencyBag;
    }

    function navigatorRecord(nav) {
        const record = weakMapHas(navigatorState, nav) === true
            ? weakMapGet(navigatorState, nav)
            : undefined;
        if (record === undefined) {
            throw new TypeError("Illegal invocation: object is not a Navigator");
        }
        return record;
    }

    class Navigator {
        constructor() {
            throw new TypeError("Illegal constructor");
        }
    }

    Object.defineProperties(Navigator.prototype, {
        userAgent: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return navigatorRecord(this).userAgent;
            },
        },
        hardwareConcurrency: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return navigatorRecord(this).hardwareConcurrency;
            },
        },
        language: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return navigatorRecord(this).language;
            },
        },
        languages: {
            __proto__: null,
            configurable: true,
            enumerable: true,
            get() {
                return navigatorRecord(this).languages;
            },
        },
    });
    defineProperty(Navigator.prototype, bootSymbolToStringTag, {
        __proto__: null,
        value: "Navigator",
        writable: false,
        enumerable: false,
        configurable: true,
    });

    const navigatorObject = Object.create(Navigator.prototype);
    weakMapSet(navigatorState, navigatorObject, {
        __proto__: null,
        userAgent: navigatorUserAgentValue,
        hardwareConcurrency: navigatorHardwareConcurrencyValue,
        language: "en-US",
        languages: navigatorLanguages,
    });

    // Private `node:process` routing for `reportError`: the emit
    // function is captured once at install time from the frozen web
    // bag, so guest replacement of `globalThis.process` (absent by
    // default, opt-in with `--node-globals`) cannot redirect or break
    // uncaught-exception delivery.
    function resolveReportProcessObject(mod) {
        if (mod === null || mod === undefined || (typeof mod !== "object" && typeof mod !== "function")) {
            return null;
        }
        try {
            if (typeof mod.emit === "function") {
                return mod;
            }
            const fallback = mod.default;
            if (
                fallback !== null && fallback !== undefined &&
                (typeof fallback === "object" || typeof fallback === "function") &&
                typeof fallback.emit === "function"
            ) {
                return fallback;
            }
        } catch (_err) {
            return null;
        }
        return null;
    }
    const reportProcessObject = resolveReportProcessObject(reportProcessBag);
    let reportProcessEmit = null;
    try {
        if (reportProcessObject !== null) {
            reportProcessEmit = reportProcessObject.emit;
        }
    } catch (_err) {
        reportProcessEmit = null;
    }

    // HTML / WinterTC `reportError(e)`: requires exactly the one
    // argument (0 arguments is a `TypeError`; `undefined` is a valid
    // reported value). Dispatches a cancelable `ErrorEvent` of type
    // `"error"` on `globalThis` when a `dispatchEvent` is installed;
    // otherwise routes to the host `uncaughtException` channel, and
    // finally to `console.error`. Reporting never throws (other than
    // the argument-count `TypeError`) and never re-enters itself.
    function reportError(error) {
        if (arguments.length < 1) {
            throw new TypeError("Failed to execute 'reportError': 1 argument required, but only 0 present");
        }
        if (reportErrorDepth > 0) {
            // Nested report while an outer report is dispatching:
            // do not drop it and do not recurse into dispatch;
            // route it to the bounded console fallback.
            reportErrorFallback(error);
            return undefined;
        }
        reportErrorDepth += 1;
        try {
            let message = "";
            try {
                if (error !== null && error !== undefined && bootIsPrototypeOf(bootErrorPrototype, error)) {
                    const rawMessage = error.message;
                    message = rawMessage === undefined ? "" : stringCoerce(rawMessage);
                } else if (typeof error === "string") {
                    message = error;
                } else if (error !== null && error !== undefined) {
                    message = stringCoerce(error);
                }
            } catch (_err) {
                message = "";
            }
            let handled = false;
            let event = null;
            try {
                event = new ErrorEvent("error", {
                    __proto__: null,
                    message: message,
                    filename: "",
                    lineno: 0,
                    colno: 0,
                    error: error === undefined ? null : error,
                    cancelable: true,
                });
                if (error === undefined) {
                    const record = weakMapHas(errorEventState, event) === true
                        ? weakMapGet(errorEventState, event)
                        : undefined;
                    if (record !== undefined) {
                        record.error = undefined;
                    }
                }
            } catch (_err) {
                event = null;
            }
            if (event !== null) {
                try {
                    const dispatch = globalThis.dispatchEvent;
                    if (typeof dispatch === "function") {
                        const result = reflectApply(dispatch, globalThis, [event]);
                        handled = result === false;
                    }
                } catch (_err) {
                    handled = false;
                }
            }
            if (!handled && reportProcessEmit !== null && reportProcessObject !== null) {
                try {
                    if (reflectApply(reportProcessEmit, reportProcessObject, ["uncaughtException", error]) === true) {
                        handled = true;
                    }
                } catch (_err) {
                    // A throwing uncaught handler must not make
                    // `reportError` itself throw.
                }
            }
            if (!handled) {
                try {
                    const proc = globalThis.process;
                    if (
                        proc !== null && proc !== undefined &&
                        (typeof proc === "object" || typeof proc === "function") &&
                        typeof proc.emit === "function" &&
                        proc !== reportProcessObject
                    ) {
                        if (reflectApply(proc.emit, proc, ["uncaughtException", error]) === true) {
                            handled = true;
                        }
                    }
                } catch (_err) {
                    // Fall through to console reporting.
                }
            }
            if (!handled) {
                try {
                    const con = globalThis.console;
                    if (con !== null && con !== undefined && typeof con.error === "function") {
                        reflectApply(con.error, con, [listenerErrorText(error)]);
                    }
                } catch (_err) {
                    // Reporting is best-effort and must never throw.
                }
            }
        } finally {
            reportErrorDepth -= 1;
        }
        return undefined;
    }

    const bindAbortFn = readExport(webBag, "bindAbort");
    if (typeof bindAbortFn === "function") {
        bindAbortFn(AbortSignal, AbortController, addAbortAlgorithm, removeAbortAlgorithm);
    }

    defineGlobal("Event", Event, false);
    defineGlobal("CustomEvent", CustomEvent, false);
    defineGlobal("ErrorEvent", ErrorEvent, false);
    defineGlobal("CloseEvent", CloseEvent, false);
    defineGlobal("MessageEvent", MessageEvent, false);
    // One-time private sink for `channels.js`: stored exactly once into
    // the holder object that only the (frozen) private web bag and the
    // node-compat factory closure can reach. Delivery code constructs
    // events from this captured constructor, never from the mutable
    // `globalThis.MessageEvent` binding.
    try {
        if (
            messageEventHolder !== null
            && messageEventHolder !== undefined
            && (typeof messageEventHolder === "object" || typeof messageEventHolder === "function")
            && (messageEventHolder.MessageEvent === null || messageEventHolder.MessageEvent === undefined)
        ) {
            defineData(messageEventHolder, "MessageEvent", MessageEvent);
        }
        if (
            messageEventHolder !== null
            && messageEventHolder !== undefined
            && (typeof messageEventHolder === "object" || typeof messageEventHolder === "function")
            && (messageEventHolder.readMessageEventData === null || messageEventHolder.readMessageEventData === undefined)
        ) {
            defineData(messageEventHolder, "readMessageEventData", readMessageEventData);
        }
    } catch (_err) {
        // The holder bag is best-effort wiring; delivery degrades to the
        // plain-object shape rather than reading a global constructor.
    }
    defineGlobal("EventTarget", EventTarget, false);
    defineGlobal("AbortSignal", AbortSignal, false);
    defineGlobal("AbortController", AbortController, false);
    defineGlobal("Navigator", Navigator, false);
    defineGlobal("navigator", navigatorObject, true);
    defineGlobal("reportError", reportError, true);
    // `WebSocket` is constructed by the node-compat factory (boot-captured
    // `node:net` / `node:tls` / `node:crypto`) once this installer hands it
    // the realm's `EventTarget` and event constructors; the frozen private
    // bag carries only the one-time binder, never the class itself.
    const bindWebSocket = readExport(webBag, "bindWebSocket");
    let WebSocketCtor = null;
    if (typeof bindWebSocket === "function") {
        try {
            WebSocketCtor = bindWebSocket({
                __proto__: null,
                EventTarget: EventTarget,
                Event: Event,
                MessageEvent: MessageEvent,
                CloseEvent: CloseEvent,
                ErrorEvent: ErrorEvent,
                DOMException: DomExceptionCtor,
            });
        } catch (_err) {
            WebSocketCtor = null;
        }
    }
    defineGlobal("WebSocket", WebSocketCtor === null ? undefined : WebSocketCtor, false);

    const STRUCTURED_CLONE_MAX_DEPTH = 100;
    const STRUCTURED_CLONE_MAX_NODES = 65536;
    const STRUCTURED_CLONE_MAX_BYTES = 64 * 1024 * 1024;
    const STRUCTURED_CLONE_MAX_TRANSFER_ITEMS = 4096;
    const makeArrayBuffer = ArrayBuffer;
    const makeUint8Array = Uint8Array;
    const makeDataView = DataView;
    const makeError = Error;
    const makeEvalError = EvalError;
    const makeRangeError = RangeError;
    const makeReferenceError = ReferenceError;
    const makeSyntaxError = SyntaxError;
    const makeTypeError = TypeError;
    const makeURIError = URIError;
    const makeAggregateError = typeof AggregateError === "function" ? AggregateError : null;
    const makeDate = Date;
    const makeRegExp = RegExp;
    const makeArray = Array;
    const objectCreate = Object.create;
    const arrayIsArray = Array.isArray;
    const numberIsInteger = Number.isInteger;
    const objectGetPrototypeOf = Object.getPrototypeOf;
    const objectIsPrototypeOf = Function.prototype.call.bind(Object.prototype.isPrototypeOf);
    const errorPrototype = makeError.prototype;
    const regExpProto = makeRegExp.prototype;
    const domExceptionPrototype = typeof DomExceptionCtor === "function"
        ? DomExceptionCtor.prototype
        : null;
    const ERROR_SUBTYPES = [
        [makeEvalError, makeEvalError.prototype],
        [makeRangeError, makeRangeError.prototype],
        [makeReferenceError, makeReferenceError.prototype],
        [makeSyntaxError, makeSyntaxError.prototype],
        [makeTypeError, makeTypeError.prototype],
        [makeURIError, makeURIError.prototype],
    ];
    if (makeAggregateError !== null) {
        ERROR_SUBTYPES.push([makeAggregateError, makeAggregateError.prototype]);
    }
    const dateGetTime = Function.prototype.call.bind(Date.prototype.getTime);
    const regExpSource = Function.prototype.call.bind(getOwnPropertyDescriptor(RegExp.prototype, "source").get);
    const regExpFlags = Function.prototype.call.bind(getOwnPropertyDescriptor(RegExp.prototype, "flags").get);
    const uint8Set = Function.prototype.call.bind(makeUint8Array.prototype.set);
    const bufferProto = typeof bufferCtor === "function" ? bufferCtor.prototype : null;
    const arrayBufferTransfer = typeof makeArrayBuffer === "function"
        && typeof makeArrayBuffer.prototype.transfer === "function"
        ? Function.prototype.call.bind(makeArrayBuffer.prototype.transfer)
        : null;
    const arrayBufferByteLength = typeof makeArrayBuffer === "function"
        && getOwnPropertyDescriptor(makeArrayBuffer.prototype, "byteLength")
        && typeof getOwnPropertyDescriptor(makeArrayBuffer.prototype, "byteLength").get === "function"
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(makeArrayBuffer.prototype, "byteLength").get)
        : null;
    const arrayBufferDetached = typeof makeArrayBuffer === "function"
        && getOwnPropertyDescriptor(makeArrayBuffer.prototype, "detached")
        && typeof getOwnPropertyDescriptor(makeArrayBuffer.prototype, "detached").get === "function"
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(makeArrayBuffer.prototype, "detached").get)
        : null;
    const typedArrayProto = typeof makeUint8Array === "function"
        ? objectGetPrototypeOf(makeUint8Array.prototype)
        : null;
    const taBuffer = typedArrayProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(typedArrayProto, "buffer").get)
        : null;
    const taByteOffset = typedArrayProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get)
        : null;
    const taByteLength = typedArrayProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(typedArrayProto, "byteLength").get)
        : null;
    const taLength = typedArrayProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(typedArrayProto, "length").get)
        : null;
    const taSymbolToStringTag = typedArrayProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get)
        : null;
    const dvProto = typeof makeDataView === "function" ? makeDataView.prototype : null;
    const dvBuffer = dvProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(dvProto, "buffer").get)
        : null;
    const dvByteOffset = dvProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(dvProto, "byteOffset").get)
        : null;
    const dvByteLength = dvProto
        ? Function.prototype.call.bind(getOwnPropertyDescriptor(dvProto, "byteLength").get)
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
        "Float16Array",
    ];
    const typedArrayByTag = new makeMap();
    const typedArrayByProto = new makeMap();
    for (let i = 0; i < TYPED_ARRAY_CTORS.length; i++) {
        const ctorName = TYPED_ARRAY_CTORS[i];
        const Ctor = globalThis[ctorName];
        if (typeof Ctor === "function" && Ctor.prototype) {
            mapSet(typedArrayByTag, ctorName, Ctor);
            mapSet(typedArrayByProto, Ctor.prototype, Ctor);
        }
    }

    function dataCloneError(message) {
        const err = new DomExceptionCtor(message, "DataCloneError");
        if (typeof err.code !== "number") {
            try {
                defineProperty(err, "code", { value: 25, configurable: true });
            } catch (_ignored) {
                err.code = 25;
            }
        }
        return err;
    }

    function isRealArrayBufferValue(value) {
        if (!arrayBufferByteLength || value === null || typeof value !== "object") return false;
        try {
            arrayBufferByteLength(value);
            return true;
        } catch (_ignored) {
            return false;
        }
    }

    function tryReadDataView(value) {
        if (!dvBuffer || value === null || typeof value !== "object") return null;
        try {
            return dvBuffer(value);
        } catch (_ignored) {
            return null;
        }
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
        if (budget.bytes + budget.transferBytes > STRUCTURED_CLONE_MAX_BYTES) {
            throw new makeRangeError("structuredClone exceeded maximum cloned size");
        }
    }

    function defineErrorField(target, key, value, enumerable) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = enumerable;
        desc.configurable = true;
        defineProperty(target, key, desc);
    }

    function isDetachedBuffer(buf) {
        if (isRealArrayBufferValue(buf) && arrayBufferDetached && arrayBufferDetached(buf)) {
            return true;
        }
        try {
            new makeUint8Array(buf, 0, 0);
            return false;
        } catch (_err) {
            return true;
        }
    }

    function isArrayIndexKey(key) {
        if (typeof key !== "string" || key.length === 0 || key.length > 10) return false;
        const n = Number(key);
        return numberIsInteger(n) && n >= 0 && n < 0xffffffff && String(n) === key;
    }

    function makePlaceholder(kind, source, extra) {
        const placeholder = Object.create(null);
        placeholder.kind = kind;
        placeholder.source = source;
        if (extra) {
            placeholder.ctor = extra.ctor;
            placeholder.offset = extra.offset;
            placeholder.length = extra.length;
            placeholder.byteLength = extra.byteLength;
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
        if (mapHas(seen, value)) return mapGet(seen, value);

        if (isRealArrayBufferValue(value)) {
            chargeNode(budget);
            if (isDetachedBuffer(value)) {
                throw dataCloneError("Cannot clone a detached ArrayBuffer");
            }
            if (setHas(transferSet, value)) {
                const placeholder = makePlaceholder("buffer", value);
                setAdd(placeholders, placeholder);
                mapSet(seen, value, placeholder);
                return placeholder;
            }
            const byteLen = arrayBufferByteLength(value);
            chargeBytes(budget, byteLen);
            const copy = new makeArrayBuffer(byteLen);
            if (byteLen > 0) {
                uint8Set(new makeUint8Array(copy), new makeUint8Array(value, 0, byteLen));
            }
            mapSet(seen, value, copy);
            return copy;
        }
        if (typeof SharedArrayBuffer === "function" && value instanceof SharedArrayBuffer) {
            throw dataCloneError("SharedArrayBuffer cannot be cloned");
        }
        if (value instanceof makeDate) {
            chargeNode(budget);
            const copy = new makeDate(dateGetTime(value));
            mapSet(seen, value, copy);
            return copy;
        }
        if (objectIsPrototypeOf(regExpProto, value)) {
            chargeNode(budget);
            const copy = new makeRegExp(regExpSource(value), regExpFlags(value));
            // HTML StructuredSerializeInternal resets RegExp.lastIndex to 0 on clone
            // rather than copying value.lastIndex (which may hold an arbitrary object).
            mapSet(seen, value, copy);
            return copy;
        }
        const blobPrivate = typeof getBlobState === "function" ? getBlobState(value) : undefined;
        if (blobPrivate !== undefined) {
            chargeNode(budget);
            const byteLen = taByteLength(blobPrivate.bytes);
            chargeBytes(budget, byteLen);
            const copiedBytes = new makeUint8Array(byteLen);
            if (byteLen > 0) {
                uint8Set(copiedBytes, blobPrivate.bytes);
            }
            const fileMeta = typeof getFileState === "function" ? getFileState(value) : undefined;
            const copy = fileMeta !== undefined
                ? createFileFromPrivateBytes(copiedBytes, fileMeta.name, blobPrivate.type, fileMeta.lastModified)
                : createBlobFromPrivateBytes(copiedBytes, blobPrivate.type);
            mapSet(seen, value, copy);
            return copy;
        }
        if (domExceptionPrototype !== null && objectIsPrototypeOf(domExceptionPrototype, value)) {
            chargeNode(budget);
            const copy = new DomExceptionCtor(stringCoerce(value.message), stringCoerce(value.name));
            mapSet(seen, value, copy);
            return copy;
        }
        if (objectIsPrototypeOf(errorPrototype, value)) {
            chargeNode(budget);
            let errorCtor = makeError;
            for (let i = 0; i < ERROR_SUBTYPES.length; i++) {
                if (objectIsPrototypeOf(ERROR_SUBTYPES[i][1], value)) {
                    errorCtor = ERROR_SUBTYPES[i][0];
                    break;
                }
            }
            let hasOwnMessage = false;
            let messageText = "";
            if (hasOwn.call(value, "message")) {
                const msgDesc = getOwnPropertyDescriptor(value, "message");
                const rawMsg = msgDesc && hasOwn.call(msgDesc, "value") ? msgDesc.value : value.message;
                if (rawMsg !== undefined) {
                    hasOwnMessage = true;
                    messageText = typeof rawMsg === "string" ? rawMsg : stringCoerce(rawMsg);
                }
            }
            const isAggregate = makeAggregateError !== null && errorCtor === makeAggregateError;
            const copy = isAggregate
                ? (hasOwnMessage ? new makeAggregateError([], messageText) : new makeAggregateError([]))
                : (hasOwnMessage ? new errorCtor(messageText) : new errorCtor());
            if (hasOwn.call(value, "name")) {
                const nameDesc = getOwnPropertyDescriptor(value, "name");
                const rawName = nameDesc && hasOwn.call(nameDesc, "value") ? nameDesc.value : value.name;
                if (rawName !== undefined) {
                    defineErrorField(
                        copy,
                        "name",
                        typeof rawName === "string" ? rawName : stringCoerce(rawName),
                        false,
                    );
                }
            }
            mapSet(seen, value, copy);
            if (hasOwn.call(value, "cause")) {
                const causeDesc = getOwnPropertyDescriptor(value, "cause");
                const rawCause = causeDesc && hasOwn.call(causeDesc, "value") ? causeDesc.value : value.cause;
                const clonedCause = structuredCloneValue(
                    rawCause,
                    seen,
                    depth + 1,
                    transferSet,
                    placeholders,
                    budget,
                );
                defineErrorField(copy, "cause", clonedCause, false);
            }
            if (hasOwn.call(value, "code")) {
                const codeDesc = getOwnPropertyDescriptor(value, "code");
                const rawCode = codeDesc && hasOwn.call(codeDesc, "value") ? codeDesc.value : value.code;
                if (rawCode !== undefined) {
                    const clonedCode = structuredCloneValue(
                        rawCode,
                        seen,
                        depth + 1,
                        transferSet,
                        placeholders,
                        budget,
                    );
                    defineErrorField(copy, "code", clonedCode, true);
                }
            }
            if (isAggregate && hasOwn.call(value, "errors")) {
                const errorsDesc = getOwnPropertyDescriptor(value, "errors");
                const rawErrors = errorsDesc && hasOwn.call(errorsDesc, "value") ? errorsDesc.value : value.errors;
                const clonedErrors = structuredCloneValue(
                    rawErrors,
                    seen,
                    depth + 1,
                    transferSet,
                    placeholders,
                    budget,
                );
                defineErrorField(copy, "errors", clonedErrors, false);
            }
            return copy;
        }
        const dvSrcBuf = tryReadDataView(value);
        if (dvSrcBuf !== null) {
            chargeNode(budget);
            if (isDetachedBuffer(dvSrcBuf)) {
                throw dataCloneError("Cannot clone a DataView with a detached ArrayBuffer");
            }
            const off = dvByteOffset(value);
            const byteLen = dvByteLength(value);
            if (setHas(transferSet, dvSrcBuf)) {
                const placeholder = makePlaceholder("dataview", dvSrcBuf, {
                    offset: off,
                    length: byteLen,
                    byteLength: byteLen,
                });
                setAdd(placeholders, placeholder);
                mapSet(seen, value, placeholder);
                return placeholder;
            }
            chargeBytes(budget, byteLen);
            const dst = new makeArrayBuffer(byteLen);
            if (byteLen > 0) {
                uint8Set(new makeUint8Array(dst), new makeUint8Array(dvSrcBuf, off, byteLen));
            }
            const copy = new makeDataView(dst);
            mapSet(seen, value, copy);
            return copy;
        }
        const taTag = taSymbolToStringTag ? taSymbolToStringTag(value) : undefined;
        if (taTag !== undefined) {
            const isBuffer = bufferProto !== null && objectIsPrototypeOf(bufferProto, value);
            const intrinsicCtor = isBuffer
                ? bufferCtor
                : (mapGet(typedArrayByTag, taTag) || mapGet(typedArrayByProto, objectGetPrototypeOf(value)) || makeUint8Array);
            chargeNode(budget);
            const srcBuf = taBuffer(value);
            if (srcBuf && isDetachedBuffer(srcBuf)) {
                throw dataCloneError("Cannot clone a TypedArray with a detached ArrayBuffer");
            }
            const off = taByteOffset(value);
            const byteLen = taByteLength(value);
            const len = taLength(value);
            if (srcBuf && setHas(transferSet, srcBuf)) {
                const placeholder = makePlaceholder(isBuffer ? "buffer-view" : "typed", srcBuf, {
                    ctor: intrinsicCtor,
                    offset: off,
                    length: len,
                    byteLength: byteLen,
                });
                setAdd(placeholders, placeholder);
                mapSet(seen, value, placeholder);
                return placeholder;
            }
            chargeBytes(budget, byteLen);
            const dst = new makeArrayBuffer(byteLen);
            if (byteLen > 0) {
                uint8Set(new makeUint8Array(dst), new makeUint8Array(srcBuf, off, byteLen));
            }
            const copy = new intrinsicCtor(dst);
            mapSet(seen, value, copy);
            return copy;
        }
        if (value instanceof Map) {
            chargeNode(budget);
            const copy = new makeMap();
            mapSet(seen, value, copy);
            mapForEach(value, (entryValue, entryKey) => {
                chargeNode(budget);
                mapSet(
                    copy,
                    structuredCloneValue(entryKey, seen, depth + 1, transferSet, placeholders, budget),
                    structuredCloneValue(entryValue, seen, depth + 1, transferSet, placeholders, budget),
                );
            });
            return copy;
        }
        if (value instanceof Set) {
            chargeNode(budget);
            const copy = new makeSet();
            mapSet(seen, value, copy);
            setForEach(value, (entry) => {
                chargeNode(budget);
                setAdd(copy, structuredCloneValue(entry, seen, depth + 1, transferSet, placeholders, budget));
            });
            return copy;
        }
        if (typeof WeakMap === "function" && value instanceof WeakMap) {
            throw dataCloneError("WeakMap cannot be cloned");
        }
        if (typeof WeakSet === "function" && value instanceof WeakSet) {
            throw dataCloneError("WeakSet cannot be cloned");
        }
        if (arrayIsArray(value)) {
            chargeNode(budget);
            const copy = new makeArray(value.length);
            mapSet(seen, value, copy);
            const keys = objectKeys(value);
            if (keys.length > STRUCTURED_CLONE_MAX_NODES - budget.nodes) {
                throw dataCloneError("structuredClone exceeded maximum object count");
            }
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                chargeNode(budget);
                if (!isArrayIndexKey(key)) continue;
                defineData(copy, key, structuredCloneValue(value[key], seen, depth + 1, transferSet, placeholders, budget));
            }
            return copy;
        }
        const proto = objectGetPrototypeOf(value);
        if (proto !== Object.prototype && proto !== null) {
            throw dataCloneError("structuredClone cannot clone this object");
        }
        chargeNode(budget);
        const copy = {};
        mapSet(seen, value, copy);
        const own = reflectOwnKeys(value);
        if (own.length > STRUCTURED_CLONE_MAX_NODES - budget.nodes) {
            throw dataCloneError("structuredClone exceeded maximum object count");
        }
        for (let i = 0; i < own.length; i++) {
            const key = own[i];
            chargeNode(budget);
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

    function validateTransferList(options, budget) {
        const transferSet = new makeSet();
        if (options === undefined || options === null) return transferSet;
        if (typeof options !== "object") {
            throw new makeTypeError("options must be an object");
        }
        if (!hasOwn.call(options, "transfer") || options.transfer === undefined) return transferSet;
        const list = options.transfer;
        if (list === null || typeof list[Symbol.iterator] !== "function") {
            throw dataCloneError("options.transfer must be an iterable of ArrayBuffer");
        }
        let count = 0;
        for (const item of list) {
            count += 1;
            if (count > STRUCTURED_CLONE_MAX_TRANSFER_ITEMS) {
                throw dataCloneError("structuredClone transfer list exceeds maximum item count");
            }
            if (!arrayBufferTransfer) {
                throw dataCloneError("ArrayBuffer.prototype.transfer is not available");
            }
            if (!isRealArrayBufferValue(item)) {
                throw dataCloneError("options.transfer contains a non-ArrayBuffer");
            }
            if (isDetachedBuffer(item)) {
                throw dataCloneError("options.transfer contains a detached ArrayBuffer");
            }
            if (setHas(transferSet, item)) {
                throw dataCloneError("options.transfer contains a duplicate ArrayBuffer");
            }
            budget.transferBytes += arrayBufferByteLength(item);
            if (budget.transferBytes > STRUCTURED_CLONE_MAX_BYTES) {
                throw new makeRangeError("structuredClone transfer list exceeds maximum byte size");
            }
            chargeNode(budget);
            setAdd(transferSet, item);
        }
        return transferSet;
    }

    function materializePlaceholder(placeholder, moved) {
        if (placeholder.kind === "buffer") return moved;
        if (placeholder.kind === "dataview") {
            return new makeDataView(moved, placeholder.offset, placeholder.byteLength);
        }
        const Ctor = placeholder.ctor;
        if (typeof Ctor === "function") {
            try {
                return new Ctor(moved, placeholder.offset, placeholder.length);
            } catch (_ignored) {
                if (placeholder.kind === "buffer-view") {
                    return new Ctor(moved, placeholder.offset, placeholder.length);
                }
            }
        }
        return new makeUint8Array(moved, placeholder.offset, placeholder.length);
    }

    function rewritePlaceholders(value, placeholders, movedBySource, seen) {
        if (value === null || value === undefined || typeof value !== "object") return value;
        if (setHas(placeholders, value)) {
            const moved = mapGet(movedBySource, value.source);
            return materializePlaceholder(value, moved);
        }
        if (setHas(seen, value)) return value;
        setAdd(seen, value);
        if (value instanceof Map) {
            const entries = [];
            mapForEach(value, (entryValue, entryKey) => {
                defineData(entries, entries.length, [entryKey, entryValue]);
            });
            mapClear(value);
            for (let i = 0; i < entries.length; i++) {
                const pair = entries[i];
                mapSet(
                    value,
                    rewritePlaceholders(pair[0], placeholders, movedBySource, seen),
                    rewritePlaceholders(pair[1], placeholders, movedBySource, seen),
                );
            }
            return value;
        }
        if (value instanceof Set) {
            const entries = [];
            setForEach(value, (entry) => {
                defineData(entries, entries.length, entry);
            });
            setClear(value);
            for (let i = 0; i < entries.length; i++) {
                setAdd(value, rewritePlaceholders(entries[i], placeholders, movedBySource, seen));
            }
            return value;
        }
        if (arrayIsArray(value)) {
            const keys = objectKeys(value);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                if (!isArrayIndexKey(key)) continue;
                const desc = getOwnPropertyDescriptor(value, key);
                if (!desc || !hasOwn.call(desc, "value")) continue;
                defineData(value, key, rewritePlaceholders(desc.value, placeholders, movedBySource, seen));
            }
            return value;
        }
        if (objectIsPrototypeOf(errorPrototype, value)) {
            const errKeys = ["cause", "code", "errors"];
            for (let i = 0; i < errKeys.length; i++) {
                const key = errKeys[i];
                if (!hasOwn.call(value, key)) continue;
                const desc = getOwnPropertyDescriptor(value, key);
                if (!desc || !hasOwn.call(desc, "value")) continue;
                const nextVal = rewritePlaceholders(desc.value, placeholders, movedBySource, seen);
                if (nextVal !== desc.value) {
                    defineErrorField(value, key, nextVal, desc.enumerable !== false);
                }
            }
            return value;
        }
        const proto = objectGetPrototypeOf(value);
        if (proto === Object.prototype || proto === null) {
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
        const movedBySource = new makeMap();
        setForEach(transferSet, (buf) => {
            mapSet(movedBySource, buf, arrayBufferTransfer(buf));
        });
        return rewritePlaceholders(cloned, placeholders, movedBySource, new makeSet());
    }

    function structuredClone(value, options) {
        const budget = { nodes: 0, bytes: 0, transferBytes: 0 };
        const transferSet = validateTransferList(options, budget);
        const placeholders = new makeSet();
        const cloned = structuredCloneValue(value, new makeMap(), 0, transferSet, placeholders, budget);
        if (setSize(transferSet) === 0) return cloned;
        let actualTransferBytes = 0;
        const liveBufferBytes = new makeMap();
        setForEach(transferSet, (buf) => {
            if (isDetachedBuffer(buf)) {
                throw dataCloneError("options.transfer contains a detached ArrayBuffer");
            }
            const bufBytes = arrayBufferByteLength(buf);
            mapSet(liveBufferBytes, buf, bufBytes);
            actualTransferBytes += bufBytes;
            if (actualTransferBytes > STRUCTURED_CLONE_MAX_BYTES) {
                throw new makeRangeError("structuredClone transfer list exceeds maximum byte size");
            }
        });
        setForEach(placeholders, (ph) => {
            if (ph.kind !== "buffer") {
                const bufBytes = mapGet(liveBufferBytes, ph.source);
                if (ph.offset + ph.byteLength > bufBytes) {
                    throw new makeRangeError("structuredClone view exceeds transferred ArrayBuffer bounds");
                }
            }
        });
        if (budget.bytes + actualTransferBytes > STRUCTURED_CLONE_MAX_BYTES) {
            throw new makeRangeError("structuredClone exceeded maximum cloned size");
        }
        return commitTransfers(transferSet, placeholders, cloned);
    }

    defineGlobal("structuredClone", structuredClone, true);
    // Late-bind the real runtime `structuredClone` into the node-compat
    // factory (same pattern as `bindDOMException` above): the factory ran
    // before this installer, so `node:perf_hooks` detail cloning reads the
    // bound function at call time instead of a factory-time snapshot.
    const bindStructuredClone = readExport(webBag, "bindStructuredClone");
    if (typeof bindStructuredClone === "function") bindStructuredClone(structuredClone);
}
