function prepareFsHost(host, web, virtualFs) {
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
    const URLCtor = web.URL;
    const Signal = web.AbortSignal;
    const Readable = web.ReadableStream;
    const Writable = web.WritableStream;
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
    const readerProto = Readable && web.ReadableStreamDefaultReader.prototype;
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
    host.asyncDisposeSymbol = typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;
    const asynchronous = host.async;
    const cwd = host.sync;
    const parse = host.path.parse;
    const exec = Function.prototype.call.bind(RegExp.prototype.exec);
    const slice = Function.prototype.call.bind(String.prototype.slice);
    const lower = Function.prototype.call.bind(String.prototype.toLowerCase);
    function anchorIteratorPath(path) {
        if (!host.isWindows) {
            if (path[0] === "/") return path;
            const base = cwd("cwd", create(null));
            return base + (base[base.length - 1] === "/" ? "" : "/") + path;
        }
        if (exec(/^(?:[/\\]{2}|[a-z]:[/\\])/i, path)) return path;
        const base = cwd("cwd", create(null));
        if (exec(/^[a-z]:/i, path)) {
            const drive = slice(path, 0, 2);
            const directory = lower(slice(base, 0, 2)) === lower(drive) ? base : drive;
            return directory + (exec(/[/\\]$/, directory) ? "" : "\\") + slice(path, 2);
        }
        if (exec(/^[/\\]/, path)) return parse(base).root + slice(path, 1);
        return base + (exec(/[/\\]$/, base) ? "" : "\\") + path;
    }
    host.async = (op, request, cancellation) => {
        if (streamOpening) {
            streamOpening = false;
            if (op === "open") request.streamOpen = true;
        }
        // The facade already anchors ordinary requests, including both
        // operands and temp dirs. Iterator effects can still be relative.
        if (!virtualFs && (op === "directoryOpen" || op === "lstat" || op === "stat" || op === "realpath")) {
            request.path = anchorIteratorPath(request.path);
        }
        return asynchronous(op, request, cancellation);
    };
    const resourceAsync = host.resourceAsync;
    host.resourceAsync = async (token, op, request, cancellation) => {
        const original = op === "read" || op === "readAt" ? host.bytes(request.data, false) : null;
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
}
