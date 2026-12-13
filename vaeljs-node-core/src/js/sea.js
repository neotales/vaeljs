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
        const BlobCtor = Blob;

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
            for (let index = 0; index < keys.length; index++) {
                const key = keys[index];
                if (typeof key === "string") out.push(key);
            }
            return out;
        }

        // Every hook result is copied into a caller-owned ArrayBuffer. The raw
        // bundle is never shared with guest code: mutating the returned bytes
        // must not change what the next lookup observes.
        function getRawAsset(key) {
            if (typeof key !== "string") throw invalidArg("key", key);
            if (!isSea()) throw notInSea();
            if (hostSeaGetRawAsset === null) throw assetNotFound(key);
            const raw = hostSeaGetRawAsset(key);
            if (raw === null || raw === undefined) throw assetNotFound(key);
            if (isRealArrayBuffer(raw)) {
                return reflectApplyIntrinsic(arrayBufferProto.slice, raw, [0]);
            }
            const view = readViewSlice(raw);
            if (view === null) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "Single-executable asset host hook must return an ArrayBuffer, TypedArray, or DataView",
                );
            }
            const length = taByteLengthOf(view);
            const copy = new ArrayBuffer(length);
            const target = new makeUint8Array(copy);
            for (let index = 0; index < length; index++) {
                target[index] = view[index];
            }
            return copy;
        }

        function getAsset(key, encoding) {
            if (encoding !== undefined && typeof encoding !== "string") {
                throw invalidArg("encoding", encoding);
            }
            const asset = getRawAsset(key);
            if (encoding === undefined) return asset;
            return new TextDecoderCtor(encoding).decode(asset);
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
            const asset = getRawAsset(key);
            return new BlobCtor([asset], options);
        }

        seaMod = Object.freeze({
            isSea,
            getAsset,
            getRawAsset,
            getAssetAsBlob,
            getAssetKeys,
        });
    }
