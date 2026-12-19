    "use strict";

    const objectCreate = Object.create;
    const objectDefineProperty = Object.defineProperty;
    const objectFreeze = Object.freeze;
    const objectKeys = Object.keys;
    const objectPrototype = Object.prototype;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const arrayIsArray = Array.isArray;
    const symbolIterator = Symbol.iterator;
    const makeUint8Array = Uint8Array;
    const makeUint16Array = Uint16Array;
    const makeWeakMap = WeakMap;
    const makeSet = Set;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeError = Error;
    const numberIsInteger = Number.isInteger;
    const mathTrunc = Math.trunc;
    const reflectApplyIntrinsic = Reflect.apply;
    const fnCall = Function.prototype.call;
    const fnBind = Function.prototype.bind;
    const fnCallBind = (fn) => reflectApplyIntrinsic(fnBind, fnCall, [fn]);
    const hasOwn = fnCallBind(Object.prototype.hasOwnProperty);
    const weakMapGet = fnCallBind(WeakMap.prototype.get);
    const weakMapSet = fnCallBind(WeakMap.prototype.set);
    const stringCoerce = String;
    const stringToUpperCase = fnCallBind(String.prototype.toUpperCase);
    const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
    const stringTrim = fnCallBind(String.prototype.trim);
    const stringReplace = fnCallBind(String.prototype.replace);
    const stringSlice = fnCallBind(String.prototype.slice);
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringStartsWith = fnCallBind(String.prototype.startsWith);
    const stringCharCodeAt = fnCallBind(String.prototype.charCodeAt);
    const stringCodePointAt = fnCallBind(String.prototype.codePointAt);
    const stringFromCharCode = String.fromCharCode;
    const arrayJoin = fnCallBind(Array.prototype.join);
    const stringifyCryptoJson = JSON.stringify;

    const typedArrayProto = Object.getPrototypeOf(makeUint8Array.prototype);
    const getter = (proto, key) => fnCallBind(getOwnPropertyDescriptor(proto, key).get);
    const taBufferOf = getter(typedArrayProto, "buffer");
    const taByteOffsetOf = getter(typedArrayProto, "byteOffset");
    const taByteLengthOf = getter(typedArrayProto, "byteLength");
    const taTagOf = getter(typedArrayProto, Symbol.toStringTag);
    const typedArraySet = fnCallBind(typedArrayProto.set);
    const typedArrayFill = fnCallBind(typedArrayProto.fill);
    const dvBufferOf = getter(DataView.prototype, "buffer");
    const dvByteOffsetOf = getter(DataView.prototype, "byteOffset");
    const dvByteLengthOf = getter(DataView.prototype, "byteLength");
    const abByteLengthOf = getter(ArrayBuffer.prototype, "byteLength");
    const sabByteLengthOf = typeof SharedArrayBuffer === "function"
        ? getter(SharedArrayBuffer.prototype, "byteLength") : null;

    function ownOpt(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    function defineDataProp(obj, name, value) {
        objectDefineProperty(obj, name, { __proto__: null, value, writable: true, enumerable: true, configurable: true });
    }

    function encodingError(Ctor, code, message) {
        const error = new Ctor(message);
        defineDataProp(error, "code", code);
        return error;
    }

    function isRealArrayBuffer(value) {
        try { abByteLengthOf(value); return true; } catch {}
        if (sabByteLengthOf) {
            try { sabByteLengthOf(value); return true; } catch {}
        }
        return false;
    }

    function readViewSlice(value) {
        if (value === null || typeof value !== "object") return null;
        if (taTagOf(value) !== undefined) {
            return new makeUint8Array(taBufferOf(value), taByteOffsetOf(value), taByteLengthOf(value));
        }
        try {
            return new makeUint8Array(dvBufferOf(value), dvByteOffsetOf(value), dvByteLengthOf(value));
        } catch {
            return null;
        }
    }

    function copyBytes(bytes) {
        const out = new makeUint8Array(taByteLengthOf(bytes));
        typedArraySet(out, bytes);
        return out;
    }

    function toArrayBufferCopy(bytes) {
        return taBufferOf(copyBytes(bytes));
    }

    function defineGlobal(name, value) {
        objectDefineProperty(globalThis, name, { __proto__: null, value, writable: true, configurable: true });
    }

    function installWebPlatform(host, allowCrypto) {
        const encoding = createTextEncoding(host.encodeUtf8, host.decodeUtf8, host.maxTextDecodeBytes);
        defineGlobal("TextEncoder", encoding.TextEncoder);
        defineGlobal("TextDecoder", encoding.TextDecoder);

        let url;
        let getSearchParamsEntries;
        let resolveObjectURL;
        let bindObjectUrlHooks;
        if (host.urlParse && host.urlUpdate) {
            const createdUrl = createUrl(host.urlParse, host.urlUpdate);
            const createdUrlPattern = createUrlPattern(createdUrl.URL);
            url = objectFreeze({
                __proto__: null,
                URL: createdUrl.URL,
                URLSearchParams: createdUrl.URLSearchParams,
                URLPattern: createdUrlPattern.URLPattern,
            });
            getSearchParamsEntries = createdUrl.getSearchParamsEntries;
            // Private object-URL registry hooks: only the trusted
            // `node:buffer` factory (which owns the Blob brand) binds
            // them; never published on `globalThis`.
            resolveObjectURL = createdUrl.resolveObjectURL;
            bindObjectUrlHooks = createdUrl.bindObjectUrlHooks;
            defineGlobal("URL", url.URL);
            defineGlobal("URLSearchParams", url.URLSearchParams);
            defineGlobal("URLPattern", url.URLPattern);
        }

        return {
            encoding,
            url,
            getSearchParamsEntries,
            resolveObjectURL,
            bindObjectUrlHooks,
            toArrayBufferCopy,
            createCrypto(extended) {
                if (!allowCrypto) return undefined;
                const web = createCrypto(host, extended);
                defineGlobal("Crypto", web.Crypto);
                defineGlobal("CryptoKey", web.CryptoKey);
                defineGlobal("SubtleCrypto", web.SubtleCrypto);
                objectDefineProperty(globalThis, "crypto", {
                    __proto__: null, get: () => web.webcryptoMod, enumerable: true, configurable: true,
                });
                return web;
            },
        };
    }
