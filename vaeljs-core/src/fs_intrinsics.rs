//! Bootstrap-only JS adapter: transport, captured Web intrinsics, and lexical
//! path delegation. Public filesystem policy lives exclusively in builtins/fs.
pub(crate) const HOST_JS: &str = r#"(() => {
    const ops = Deno.core.ops;
    const syncOp = ops.op_vael_fs_sync;
    const submit = ops.op_vael_fs_submit;
    const join = ops.op_vael_fs_join;
    const cancelOp = ops.op_vael_fs_cancel;
    const register = ops.op_vael_fs_register;
    const isProxy = ops.op_vael_fs_is_proxy;
    const isOrdinaryObject = ops.op_vael_fs_is_ordinary_object;
    const byteOp = ops.op_vael_fs_bytes;
    const encodeOp = ops.op_vael_fs_encode;
    const decodeOp = ops.op_vael_fs_decode;
    const create = Object.create;
    const define = Object.defineProperty;
    const ownKeys = Reflect.ownKeys;
    const descriptor = Object.getOwnPropertyDescriptor;
    const apply = Reflect.apply;
    const construct = Reflect.construct;
    const bind = Function.prototype.call.bind(Function.prototype.bind);
    const call = (fn, receiver, args) => apply(fn, receiver, args);
    const weakGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const setAdd = Function.prototype.call.bind(Set.prototype.add);
    const setDelete = Function.prototype.call.bind(Set.prototype.delete);
    const setEach = Function.prototype.call.bind(Set.prototype.forEach);
    const NativeSet = Set;
    const ErrorCtor = Error;
    const RegExpExec = Function.prototype.call.bind(RegExp.prototype.exec);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const lower = Function.prototype.call.bind(String.prototype.toLowerCase);
    const subscriptions = new WeakMap();
    let api;
    let path;
    let urlParts, signalState, subscribe, reader, Readable, Writable;
    let pendingStreamOpen = false;
    const isWindows = ops.op_vael_path_is_windows();
    const urlFields = ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"];
    function field(value, key) {
        const d = descriptor(value, key);
        return d === undefined ? undefined : d.value;
    }
    function unwrap(response) {
        if (response.ok) return response.value;
        if (response.name === "SubdirectoryMoveError") {
            // Constructor arguments are validated but never included in errors.
            throw new api.SubdirectoryMoveError(".", ".");
        }
        const error = new ErrorCtor(response.message);
        define(error, "name", { __proto__: null, value: response.name,
            writable: true, configurable: true });
        define(error, "code", { __proto__: null, value: response.code,
            writable: true, enumerable: true, configurable: true });
        throw error;
    }
    function wire(request) {
        const dto = create(null);
        const names = ownKeys(request);
        for (let i = 0; i < names.length; i++) {
            const key = names[i];
            if (key !== "data" && key !== "stream" && key !== "options") dto[key] = request[key];
        }
        const options = create(null);
        const inputOptions = field(request, "options");
        if (inputOptions) {
            const names = ownKeys(inputOptions);
            for (let i = 0; i < names.length; i++) {
                const key = names[i];
                if (key !== "signal") options[key] = inputOptions[key];
            }
        }
        dto.options = options;
        return dto;
    }
    function anchorIteratorPath(raw) {
        // Iterator effects bypass the shared scalar path capture. Anchor only
        // the cwd prefix; never simplify the suffix before native lookup.
        if (!isWindows && raw[0] === "/") return raw;
        if (isWindows && RegExpExec(/^(?:[/\\]{2}|[a-z]:[/\\])/i, raw)) return raw;
        const cwd = unwrap(syncOp("cwd", { __proto__: null }, undefined, 0));
        if (!isWindows) return cwd + (RegExpExec(/\/$/, cwd) ? "" : "/") + raw;
        if (RegExpExec(/^[a-z]:/i, raw)) {
            const drive = stringSlice(raw, 0, 2);
            const base = lower(stringSlice(cwd, 0, 2)) === lower(drive) ? cwd : drive;
            return base + (RegExpExec(/[/\\]$/, base) ? "" : "\\") + stringSlice(raw, 2);
        }
        if (RegExpExec(/^[/\\]/, raw)) return paths().parse(cwd).root + stringSlice(raw, 1);
        return cwd + (RegExpExec(/[/\\]$/, cwd) ? "" : "\\") + raw;
    }
    function paths() {
        if (!path) path = Vael.getBuiltInModule("vael:path");
        return path;
    }
    async function asyncCall(token, op, request, cancellation) {
        const streamOpen = token === 0 && op === "open" && pendingStreamOpen;
        if (streamOpen) pendingStreamOpen = false;
        const dto = wire(request);
        if (streamOpen) dto.streamWrite = true;
        if (token === 0 && (op === "directoryOpen" || op === "stat" || op === "lstat" || op === "realpath")) {
            dto.path = anchorIteratorPath(dto.path);
        }
        const id = unwrap(submit(op, dto, field(request, "data"), token));
        let state;
        if (cancellation !== null && cancellation !== undefined) {
            state = weakGet(subscriptions, cancellation);
            if (!state) {
                state = { __proto__: null, aborted: cancellation.aborted, ids: new NativeSet() };
                weakSet(subscriptions, cancellation, state);
                define(cancellation, "aborted", {
                    __proto__: null, enumerable: true, configurable: false,
                    get() { return state.aborted; },
                    set(value) {
                        state.aborted = value;
                        if (value) setEach(state.ids, id => cancelOp(id));
                    },
                });
            }
            setAdd(state.ids, id);
            if (state.aborted) cancelOp(id);
        }
        try {
            const result = await join(id);
            const inputOptions = field(request, "options");
            const inputSignal = inputOptions === undefined ? undefined : field(inputOptions, "signal");
            if (!result.ok && result.code === "VAEL_FS_ABORTED" && inputSignal !== undefined) {
                const error = new ErrorCtor("Filesystem operation aborted");
                const signal = signalState(inputSignal);
                const names = ["name", "code", "cause"];
                const values = ["AbortError", "VAEL_FS_ABORTED", signal.reason];
                for (let i = 0; i < names.length; i++) {
                    const key = names[i];
                    define(error, key, { __proto__: null, value: values[i], writable: true,
                        configurable: true, enumerable: key === "code" });
                }
                throw error;
            }
            return unwrap(result);
        }
        finally { if (state) setDelete(state.ids, id); }
    }
    const host = {
        __proto__: null, isProxy, isOrdinaryObject,
        urlParts(value) { return urlParts(value); },
        signalState(value) { return signalState(value); },
        subscribe(signal, callback) { return subscribe(signal, callback); },
        bytes: byteOp,
        encode(value) { return unwrap(encodeOp(value)); },
        decode(value) { return unwrap(decodeOp(value)); },
        streamReader(value, acquire) {
            const result = reader(value, acquire);
            // The shared driver acquires its reader immediately before its
            // temporary open, with no intervening user turn. Mark that owned
            // open so mode applies to the handle, unlike public open's
            // creation-only mode. No path-based chmod or extra file is used.
            if (acquire && result !== null) pendingStreamOpen = true;
            return result;
        },
        ReadableStream: function (...args) { return construct(Readable, args); },
        WritableStream: function (...args) { return construct(Writable, args); },
        disposeSymbol: Symbol.dispose,
        asyncDisposeSymbol: typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null,
        isWindows,
        path: {
            __proto__: null,
            resolve(...args) { return apply(paths().resolve, undefined, args); },
            normalize(value) { return paths().normalize(value); },
            basename(value) { return paths().basename(value); },
            join(...args) { return apply(paths().join, undefined, args); },
            isAbsolute(value) { return paths().isAbsolute(value); },
            parse(value) { return paths().parse(value); },
            stripTrailing(value) {
                const p = paths(), root = p.parse(value).root;
                let end = value.length;
                while (end > root.length && RegExpExec(host.isWindows ? /[/\\]$/ : /\/$/, stringSlice(value, 0, end))) end--;
                return stringSlice(value, 0, end);
            },
        },
        sync(op, request) { return unwrap(syncOp(op, wire(request), field(request, "data"), 0)); },
        async(op, request, cancellation) { return asyncCall(0, op, request, cancellation); },
        resourceSync(token, op, request) { return unwrap(syncOp(op, wire(request), field(request, "data"), token)); },
        resourceAsync(token, op, request, cancellation) { return asyncCall(token, op, request, cancellation); },
        registerResource: register,
        setApi(value) { api = value; },
    };
    define(globalThis, "__vaelFsSignalHooks", { __proto__: null, configurable: true,
        value(stateHook, subscribeHook) {
            signalState = stateHook; subscribe = subscribeHook;
            // Stash the sealed signal-state hook for Rust consumers
            // (`vael:freebsd/*` AbortSignal validation) under a
            // non-configurable, non-writable hidden global: the
            // hook reads the WebGlobals WeakMap brand state directly
            // (`null` for unbranded receivers such as
            // `Object.create(AbortSignal.prototype)`), and user code
            // cannot delete or replace it after bootstrap.
            if (descriptor(globalThis, "__vaelFsSignalStateHook") === undefined) {
                define(globalThis, "__vaelFsSignalStateHook", { __proto__: null,
                    value: stateHook, writable: false, configurable: false, enumerable: false });
            }
            // Same sealed stash for the subscribe hook (live
            // AbortSignal subscription for Rust consumers such as
            // vael:freebsd/rc admission cancellation).
            if (descriptor(globalThis, "__vaelFsSignalSubscribeHook") === undefined && subscribeHook) {
                define(globalThis, "__vaelFsSignalSubscribeHook", { __proto__: null,
                    value: subscribeHook, writable: false, configurable: false, enumerable: false });
            }
            // Hand the same pristine hooks to the vael.js bootstrap's
            // private abort-signal slot (temporary sink, deleted
            // before user code runs) so the lazy `vael:fetch` factory
            // captures them from the frozen bootstrap bag instead of
            // reading replaceable `globalThis.signalState` /
            // `globalThis.subscribe` at first import. Only this
            // genuine web-globals installer path notifies: the
            // private-namespace fallback in `__vaelFsConfigure`
            // brands a shadow AbortSignal class and must not
            // displace fetch's event-listener fallback there.
            try {
                const sink = globalThis.__vaelAbortSignalSink;
                if (typeof sink === "function") sink(signalState, subscribe);
            } catch {}
        } });
    define(globalThis, "__vaelFsConfigure", { __proto__: null, configurable: true, value(privateWeb) {
        const publicStreams = typeof globalThis.ReadableStream === "function" &&
            typeof globalThis.ReadableStreamDefaultReader === "function" &&
            typeof globalThis.WritableStream === "function";
        const URLCtor = globalThis.URL;
        const getters = create(null);
        for (let i = 0; i < urlFields.length; i++) getters[urlFields[i]] = descriptor(URLCtor.prototype, urlFields[i]).get;
        urlParts = value => {
            if (isProxy(value)) return null;
            try {
                const result = create(null);
                for (let i = 0; i < urlFields.length; i++) result[urlFields[i]] = call(getters[urlFields[i]], value, []);
                return result;
            } catch { return null; }
        };
        const fallback = publicStreams && signalState ? null : privateWeb();
        if (!signalState) {
            signalState = fallback.signalState;
            subscribe = fallback.subscribe;
        }
        // Private-fallback path: stash the final sealed hook for
        // Rust consumers exactly as the `__vaelFsSignalHooks` setter
        // does (first stashed hook wins; see above).
        if (signalState && descriptor(globalThis, "__vaelFsSignalStateHook") === undefined) {
            define(globalThis, "__vaelFsSignalStateHook", { __proto__: null,
                value: signalState, writable: false, configurable: false, enumerable: false });
        }
        if (subscribe && descriptor(globalThis, "__vaelFsSignalSubscribeHook") === undefined) {
            define(globalThis, "__vaelFsSignalSubscribeHook", { __proto__: null,
                value: subscribe, writable: false, configurable: false, enumerable: false });
        }
        const streams = publicStreams ? globalThis : fallback;
        Readable = streams.ReadableStream;
        Writable = streams.WritableStream;
        const locked = descriptor(Readable.prototype, "locked").get;
        const getReader = Readable.prototype.getReader;
        const prototype = streams.ReadableStreamDefaultReader.prototype;
        const read = prototype.read, cancel = prototype.cancel, release = prototype.releaseLock;
        reader = (value, acquire) => {
            if (isProxy(value)) return null;
            try { call(locked, value, []); } catch { return null; }
            if (!acquire) return true;
            const actual = call(getReader, value, []);
            return { __proto__: null, read: bind(read, actual),
                cancel: bind(cancel, actual), releaseLock: bind(release, actual) };
        };
    } });
    return host;
})()"#;

pub(crate) fn configure_js() -> String {
    use vaeljs_builtins::web_intrinsics::{STREAM_WEB_JS, WEB_GLOBALS_JS};
    [
        r#"(() => {
    globalThis.__vaelFsConfigure(() => {
        // The shared installer writes only into this lexical namespace.
        const globalThis = Object.create(null);
        const fnCallBind = fn => Function.prototype.call.bind(fn);
        const makeTypeError = TypeError, makeRangeError = RangeError, makeError = Error;
        const makeWeakMap = WeakMap, makeSet = Set;
        const numberIsFinite = Number.isFinite;
        const weakMapGet = fnCallBind(WeakMap.prototype.get);
        const weakMapSet = fnCallBind(WeakMap.prototype.set);
        const objectCreate = Object.create, objectFreeze = Object.freeze;
        const getPrototypeOf = Object.getPrototypeOf;
        const ownOpt = (obj, key) => Object.hasOwn(obj, key) ? obj[key] : undefined;
        const makeNodeError = (Ctor, code, message) => {
            const error = new Ctor(message);
            Object.defineProperty(error, "code", { __proto__: null, value: code });
            return error;
        };
        "#,
        STREAM_WEB_JS,
        r#"
        let signalState, subscribe;
        const modules = {
            __proto__: null,
            "node:stream/web": streamWebMod,
            __vaelWebGlobals: { __proto__: null, bindAbort(Signal, _Controller, add, remove) {
                const aborted = fnCallBind(Object.getOwnPropertyDescriptor(Signal.prototype, "aborted").get);
                const reason = fnCallBind(Object.getOwnPropertyDescriptor(Signal.prototype, "reason").get);
                const noop = () => {};
                signalState = value => {
                    if (!add(value, noop)) return null;
                    remove(value, noop);
                    return { __proto__: null, aborted: aborted(value), reason: reason(value) };
                };
                subscribe = (signal, callback) => {
                    if (!add(signal, callback)) throw new TypeError("Expected AbortSignal");
                    return () => remove(signal, callback);
                };
            } },
        };
        ("#,
        WEB_GLOBALS_JS,
        r#")(modules);
        globalThis.signalState = signalState;
        globalThis.subscribe = subscribe;
        return globalThis;
    });
    delete globalThis.__vaelFsConfigure;
    delete globalThis.__vaelFsSignalHooks;
})()"#,
    ]
    .concat()
}
