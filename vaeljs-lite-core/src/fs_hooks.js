(function prepareFsHost(host) {
    "use strict";
    const apply = Reflect.apply;
    const descriptor = Object.getOwnPropertyDescriptor;
    const define = Object.defineProperty;
    const create = Object.create;
    const freeze = Object.freeze;
    const NativeError = Error;
    const NativeTypeError = TypeError;
    const Uint8 = Uint8Array;
    const getBuffer = descriptor(Object.getPrototypeOf(Uint8.prototype), "buffer").get;
    const offset = descriptor(Object.getPrototypeOf(Uint8.prototype), "byteOffset").get;
    const length = descriptor(Object.getPrototypeOf(Uint8.prototype), "byteLength").get;
    const resizable = descriptor(ArrayBuffer.prototype, "resizable")?.get;
    const nativeBytes = host.bytes;
    host.bytes = (value, copy) => {
        const alias = nativeBytes(value, false);
        if (resizable && apply(resizable, apply(getBuffer, alias, []), [])) {
            throw new NativeTypeError("Resizable buffer unsupported");
        }
        return copy ? nativeBytes(alias, true) : alias;
    };
    const URLCtor = globalThis.URL;
    const Signal = globalThis.AbortSignal;
    const Readable = globalThis.ReadableStream;
    const Writable = globalThis.WritableStream;
    const fields = ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"];
    const urlGetters = URLCtor && fields.map(name => descriptor(URLCtor.prototype, name).get);
    host.urlParts = value => {
        if (!urlGetters || host.isProxy(value)) return null;
        try {
            const result = create(null);
            for (let i = 0; i < fields.length; i++) result[fields[i]] = apply(urlGetters[i], value, []);
            return result;
        } catch { return null; }
    };
    const aborted = Signal && descriptor(Signal.prototype, "aborted").get;
    const reason = Signal && descriptor(Signal.prototype, "reason").get;
    const add = Signal && Signal.prototype.addEventListener;
    const remove = Signal && Signal.prototype.removeEventListener;
    host.signalState = value => {
        if (!aborted || host.isProxy(value) || !host.signalBrand?.(value)) return null;
        try { return { aborted: apply(aborted, value, []), reason: apply(reason, value, []) }; }
        catch { return null; }
    };
    host.subscribe = (signal, callback) => {
        if (host.signalSubscribe) return host.signalSubscribe(signal, callback);
        apply(add, signal, ["abort", callback]);
        let active = true;
        return () => { if (active) { active = false; apply(remove, signal, ["abort", callback]); } };
    };
    const locked = Readable && descriptor(Readable.prototype, "locked").get;
    const getReader = Readable && Readable.prototype.getReader;
    // Capture reader methods from the intrinsic prototype, not a caller's reader.
    const readerProto = Readable && globalThis.ReadableStreamDefaultReader.prototype;
    const read = readerProto && readerProto.read;
    const cancel = readerProto && readerProto.cancel;
    const release = readerProto && readerProto.releaseLock;
    let streamOpening = false;
    host.streamReader = (value, acquire) => {
        if (!locked || host.isProxy(value)) return null;
        try { apply(locked, value, []); } catch { return null; }
        if (!acquire) return true;
        const reader = apply(getReader, value, []);
        // Facade streamWrite dispatches its temporary open immediately after
        // acquisition, with no intervening await or guest callback.
        streamOpening = true;
        return {
            read: () => apply(read, reader, []),
            cancel: reason => apply(cancel, reader, [reason]),
            releaseLock: () => apply(release, reader, []),
        };
    };
    function unavailable() {
        const error = new NativeError("Streams unavailable");
        define(error, "code", { value: "VAEL_FS_UNSUPPORTED" });
        throw error;
    }
    host.ReadableStream = Readable || unavailable;
    host.WritableStream = Writable || unavailable;
    host.disposeSymbol = Symbol.dispose || Symbol("dispose");
    const asynchronous = host.async;
    const resolve = host.path.resolve;
    host.async = (op, request, cancellation) => {
        if (streamOpening) {
            streamOpening = false;
            if (op === "open") request.streamOpen = true;
        }
        // Traversal effects and temp-dir options also enter here. Snapshot cwd
        // on the engine thread, not later on a worker; symlink text is literal.
        if (request.path !== undefined && op !== "symlink" && op !== "ensureSymlink") {
            request.path = resolve(request.path);
        }
        if (request.to !== undefined) request.to = resolve(request.to);
        if (request.options?.dir !== undefined) request.options.dir = resolve(request.options.dir);
        return asynchronous(op, request, cancellation);
    };
    const resourceAsync = host.resourceAsync;
    host.resourceAsync = async (token, op, request, cancellation) => {
        const original = op === "read" ? host.bytes(request.data, false) : null;
        const result = await resourceAsync(token, op, request, cancellation);
        if (original) {
            const current = host.bytes(request.data, false);
            if (apply(getBuffer, original, []) !== apply(getBuffer, current, []) ||
                apply(offset, original, []) !== apply(offset, current, []) ||
                apply(length, original, []) !== apply(length, current, [])) {
                throw new NativeTypeError("Read buffer changed");
            }
        }
        return result;
    };
    return freeze(host);
})
