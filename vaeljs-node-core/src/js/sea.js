    // -------------------------------------------------------------------------
    // node:sea (V8 + QuickJS, including wasm32)
    // -------------------------------------------------------------------------
    let seaMod = null;

    {
        // Capture the optional embedder hooks before any guest code runs. A
        // later `Object.prototype.seaIsSea` (or similar) must never turn a
        // normal runtime into a single-executable application.
        const hostSeaIsSea = typeof host.seaIsSea === "function" ? host.seaIsSea : null;
        const hostSeaGetAssetKeys = typeof host.seaGetAssetKeys === "function"
            ? host.seaGetAssetKeys
            : null;
        const hostSeaGetRawAsset = typeof host.seaGetRawAsset === "function"
            ? host.seaGetRawAsset
            : null;
        const TextDecoderCtor = TextDecoder;

        // A TextDecoder takes its options object by property lookup, so
        // `Object.prototype.fatal`/`ignoreBOM` pollution could change decoding.
        // A null-prototype options object has no inherited properties at all.
        const TEXT_DECODER_OPTIONS = { __proto__: null };

        function invalidArg(name, value) {
            return makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "${name}" argument must be of type string.${formatArgTypeReceived(value)}`,
            );
        }

        function notInSea() {
            return makeNodeError(
                makeError,
                "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION",
                "Operation cannot be invoked when not in a single-executable application",
            );
        }

        function assetNotFound(key) {
            return makeNodeError(
                makeError,
                "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND",
                `Cannot find asset '${key}' in single executable application`,
            );
        }

        function isSea() {
            return hostSeaIsSea !== null && hostSeaIsSea() === true;
        }

        function getAssetKeys() {
            if (!isSea()) throw notInSea();
            const keys = hostSeaGetAssetKeys === null ? [] : hostSeaGetAssetKeys();
            if (!arrayIsArray(keys)) return [];
            const out = [];
            let count = 0;
            for (let index = 0; index < keys.length; index++) {
                const key = keys[index];
                if (typeof key === "string") {
                    defineDataProp(out, count, key);
                    count++;
                }
            }
            return out;
        }

        // Every hook result is copied into a caller-owned ArrayBuffer. The raw
        // bundle is never shared with guest code: mutating the returned bytes
        // must not change what the next lookup observes. The copy uses
        // `makeArrayBuffer` + `typedArraySet` rather than `ArrayBuffer#slice`
        // or per-byte assignment, so neither `ArrayBuffer[Symbol.species]` nor
        // an indexed-property trap can corrupt the copy.
        function getRawAsset(key) {
            if (typeof key !== "string") throw invalidArg("key", key);
            if (!isSea()) throw notInSea();
            if (hostSeaGetRawAsset === null) throw assetNotFound(key);
            const raw = hostSeaGetRawAsset(key);
            if (raw === null || raw === undefined) throw assetNotFound(key);
            let view;
            if (isRealArrayBuffer(raw)) {
                view = new makeUint8Array(raw);
            } else {
                view = readViewSlice(raw);
                if (view === null) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "Single-executable asset host hook must return an ArrayBuffer, TypedArray, or DataView",
                    );
                }
            }
            const length = taByteLengthOf(view);
            const copy = new makeArrayBuffer(length);
            typedArraySet(new makeUint8Array(copy), view);
            return copy;
        }

        function getAsset(key, encoding) {
            if (encoding !== undefined && typeof encoding !== "string") {
                throw invalidArg("encoding", encoding);
            }
            const asset = getRawAsset(key);
            if (encoding === undefined) return asset;
            return new TextDecoderCtor(encoding, TEXT_DECODER_OPTIONS).decode(asset);
        }

        function getAssetAsBlob(key, options) {
            if (typeof key !== "string") throw invalidArg("key", key);
            if (options !== undefined && (options === null || typeof options !== "object")) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"options\" argument must be of type object.",
                );
            }
            const type = options === undefined ? undefined : ownOpt(options, "type");
            const asset = getRawAsset(key);
            // Build the Blob from private bytes so `Array.prototype[Symbol.iterator]`
            // pollution of the `[asset]` bits array cannot alter the payload, and
            // so reads stay within the 64 MiB Blob bound.
            return createBlobFromPrivateBytes(new makeUint8Array(asset), type);
        }

        seaMod = Object.freeze({
            isSea,
            getAsset,
            getRawAsset,
            getAssetAsBlob,
            getAssetKeys,
        });
    }
