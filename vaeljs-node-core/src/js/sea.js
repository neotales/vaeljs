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
        const hostSeaAssetLength = typeof host.seaAssetLength === "function"
            ? host.seaAssetLength
            : null;
        const TextDecoderCtor = TextDecoder;
        // Boot-captured decode (R2 Sec M3, R3 Sec M1): the lazy group
        // receives `textDecoderDecode` through `coreDeps`, captured when
        // the core factory ran — before any guest code. Replacing
        // `TextDecoder.prototype.decode` before (or after) this module
        // loads must never intercept `getAsset` decoding, so never bind
        // `TextDecoderCtor.prototype.decode` lazily on first import. The
        // eager factory has no `coreDeps` binding and runs only at boot,
        // before guest code, so its fallback capture is equally safe.
        const seaTextDecoderDecode = typeof textDecoderDecode === "function"
            ? textDecoderDecode
            : fnCallBind(TextDecoderCtor.prototype.decode);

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
                `Cannot find asset ${key} for the single executable application`,
            );
        }

        function decodeTooLarge() {
            return makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "BufferSource exceeds the byte limit",
            );
        }

        function isSea() {
            return hostSeaIsSea !== null && hostSeaIsSea() === true;
        }

        // Length probe used to reject over-limit assets before any bytes are
        // copied. Returns null when the asset is absent (or no length hook
        // exists, in which case callers fall back to the copy-then-check
        // path through getRawAsset).
        function assetLength(key) {
            if (hostSeaAssetLength === null) return null;
            const length = hostSeaAssetLength(key);
            return typeof length === "number" && length >= 0 ? length : null;
        }

        // Existence + 64 MiB pre-check. Assumes `key` was already type-checked
        // and the SEA check already ran. With a length hook this throws
        // ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND for a missing key
        // and ERR_OUT_OF_RANGE for an oversized asset, both before the asset
        // bytes are copied and before any caller-supplied options are read.
        function checkAssetLength(key) {
            if (hostSeaAssetLength === null) return;
            const length = assetLength(key);
            if (length === null) throw assetNotFound(key);
            if (length > MAX_TO_BYTES) throw decodeTooLarge();
        }

        // The bundle is immutable, so project the key table once and hand
        // out cheap copies. Guest mutation of a returned array can never
        // poison later calls because the cached template is never returned.
        let cachedAssetKeys = null;
        if (hostSeaIsSea !== null && hostSeaGetAssetKeys !== null) {
            try {
                if (hostSeaIsSea() === true) {
                    const keys = hostSeaGetAssetKeys();
                    if (arrayIsArray(keys)) {
                        const projected = [];
                        let count = 0;
                        for (let index = 0; index < keys.length; index++) {
                            const key = keys[index];
                            if (typeof key === "string") {
                                defineDataProp(projected, count, key);
                                count++;
                            }
                        }
                        cachedAssetKeys = projected;
                    }
                }
            } catch {
                cachedAssetKeys = null;
            }
        }

        function getAssetKeys() {
            if (!isSea()) throw notInSea();
            if (cachedAssetKeys !== null) {
                // Indexed copy via defineDataProp (R2, Sec M3): never
                // consults `Array[Symbol.species]` through slice.
                const out = [];
                for (let index = 0; index < cachedAssetKeys.length; index++) {
                    defineDataProp(out, index, cachedAssetKeys[index]);
                }
                return out;
            }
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

        // Every hook result is a fresh, caller-owned buffer produced by the
        // host copy out of the bundle, so a view covering its whole backing
        // store can be returned directly without a second JS-side copy.
        // Partial views and SharedArrayBuffer-backed views keep the
        // defensive copy into a caller-owned ArrayBuffer. The copy uses
        // `makeArrayBuffer` + `typedArraySet` rather than
        // `ArrayBuffer#slice` or per-byte assignment, so neither
        // `ArrayBuffer[Symbol.species]` nor an indexed-property trap can
        // corrupt it.
        function getRawAsset(key) {
            if (typeof key !== "string") throw invalidArg("key", key);
            if (!isSea()) throw notInSea();
            if (hostSeaGetRawAsset === null) throw assetNotFound(key);
            const raw = hostSeaGetRawAsset(key);
            if (raw === null || raw === undefined) throw assetNotFound(key);
            // R2 (Sec M3): a direct SharedArrayBuffer is never handed
            // out; it falls through to the copy into a fresh non-shared
            // ArrayBuffer below.
            if (isRealArrayBuffer(raw) && !isSharedArrayBuffer(raw)) return raw;
            const view = isSharedArrayBuffer(raw) ? new makeUint8Array(raw) : readViewSlice(raw);
            if (view === null) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "Single-executable asset host hook must return an ArrayBuffer, TypedArray, or DataView",
                );
            }
            try {
                const buffer = taBufferOf(view);
                if (
                    taByteOffsetOf(view) === 0
                    && taByteLengthOf(view) === abByteLengthOf(buffer)
                    && !isSharedArrayBuffer(buffer)
                ) {
                    return buffer;
                }
            } catch {}
            const length = taByteLengthOf(view);
            const copy = new makeArrayBuffer(length);
            typedArraySet(new makeUint8Array(copy), view);
            return copy;
        }

        function getAsset(key, encoding) {
            if (encoding !== undefined && typeof encoding !== "string") {
                throw invalidArg("encoding", encoding);
            }
            if (encoding === undefined) return getRawAsset(key);
            if (typeof key !== "string") throw invalidArg("key", key);
            if (!isSea()) throw notInSea();
            // Existence is resolved (via the length probe) and the encoding
            // label validated before the 64 MiB bound rejects, matching
            // Node's order: getRawAsset, then TextDecoder construction,
            // then decode.
            if (hostSeaAssetLength !== null && assetLength(key) === null) {
                throw assetNotFound(key);
            }
            const decoder = new TextDecoderCtor(encoding, TEXT_DECODER_OPTIONS);
            checkAssetLength(key);
            const asset = getRawAsset(key);
            return seaTextDecoderDecode(decoder, asset);
        }

        function getAssetAsBlob(key, options) {
            if (typeof key !== "string") throw invalidArg("key", key);
            if (!isSea()) throw notInSea();
            // Resolve the asset (and its 64 MiB bound) before touching
            // `options`, matching Node: getRawAsset runs first, then the
            // Blob constructor converts the options bag. `null` is a legal
            // empty dictionary there. The `type` read stays own-property
            // only (Node honours inherited `type`); see sea.d.ts.
            checkAssetLength(key);
            const asset = getRawAsset(key);
            if (abByteLengthOf(asset) > MAX_TO_BYTES) throw decodeTooLarge();
            let type;
            if (options === undefined || options === null) {
                type = undefined;
            } else if (typeof options !== "object") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"options\" argument must be of type object.",
                );
            } else {
                type = ownOpt(options, "type");
            }
            // Build the Blob from private bytes so `Array.prototype[Symbol.iterator]`
            // pollution of the `[asset]` bits array cannot alter the payload, and
            // so reads stay within the 64 MiB Blob bound.
            return createBlobFromPrivateBytes(new makeUint8Array(asset), type);
        }

        // Parity with Node's plain `module.exports` object: extensible and
        // with writable bindings, so test doubles can stub exports. The
        // internal implementations above keep referencing the captured
        // locals, so replacing a property never affects sibling accessors.
        seaMod = {
            isSea,
            getAsset,
            getRawAsset,
            getAssetAsBlob,
            getAssetKeys,
        };
    }
