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
    const TypeErrorCtor = TypeError;
    const RegExpExec = Function.prototype.call.bind(RegExp.prototype.exec);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const subscriptions = new WeakMap();
    let api;
    let path;
    let urlParts = () => null;
    let signalState = () => null;
    let subscribe = () => { throw new TypeErrorCtor("Expected AbortSignal"); };
    let reader = () => null;
    let pendingStreamOpen = false;
    function unsupported() {
        const error = new ErrorCtor("Filesystem streams are unavailable");
        define(error, "name", { __proto__: null, value: "Error",
            writable: true, configurable: true });
        define(error, "code", { __proto__: null, value: "VAEL_FS_UNSUPPORTED",
            enumerable: true, writable: true, configurable: true });
        throw error;
    }
    let Readable = unsupported;
    let Writable = unsupported;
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
        // Temp directory paths are not resolved by the shared prepare(), and
        // iteration effects can contain relative paths. Snapshot before dispatch.
        return dto;
    }
    function capturePaths(op, dto) {
        const p = paths();
        if (dto.path && op !== "symlink" && op !== "ensureSymlink") dto.path = p.resolve(dto.path);
        if (dto.to) dto.to = p.resolve(dto.to);
        if (dto.options.dir) dto.options.dir = p.resolve(dto.options.dir);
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
        if (token === 0) capturePaths(op, dto);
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
        __proto__: null, isProxy,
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
        isWindows: Deno.core.ops.op_vael_path_is_windows(),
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
        value(stateHook, subscribeHook) { signalState = stateHook; subscribe = subscribeHook; } });
    define(globalThis, "__vaelFsConfigure", { __proto__: null, configurable: true, value() {
        const URLCtor = globalThis.URL;
        if (typeof URLCtor === "function") {
            const fields = ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"];
            const getters = create(null);
            for (let i = 0; i < fields.length; i++) getters[fields[i]] = descriptor(URLCtor.prototype, fields[i]).get;
            urlParts = value => {
                if (isProxy(value)) return null;
                try {
                    const result = create(null);
                    for (let i = 0; i < fields.length; i++) result[fields[i]] = call(getters[fields[i]], value, []);
                    return result;
                } catch { return null; }
            };
        }
        if (typeof globalThis.ReadableStream === "function") {
            Readable = globalThis.ReadableStream;
            Writable = globalThis.WritableStream;
            const locked = descriptor(Readable.prototype, "locked").get;
            const getReader = Readable.prototype.getReader;
            const prototype = globalThis.ReadableStreamDefaultReader.prototype;
            const read = prototype.read, cancel = prototype.cancel, release = prototype.releaseLock;
            reader = (value, acquire) => {
                if (isProxy(value)) return null;
                try { call(locked, value, []); } catch { return null; }
                if (!acquire) return true;
                const actual = call(getReader, value, []);
                return { __proto__: null, read: bind(read, actual),
                    cancel: bind(cancel, actual), releaseLock: bind(release, actual) };
            };
        }
    } });
    return host;
})()"#;

pub(crate) const CONFIGURE_JS: &str = r#"(() => {
    globalThis.__vaelFsConfigure();
    delete globalThis.__vaelFsConfigure;
    delete globalThis.__vaelFsSignalHooks;
})()"#;
