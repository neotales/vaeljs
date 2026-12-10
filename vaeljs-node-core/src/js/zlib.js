    // -------------------------------------------------------------------------
    // node:zlib
    // -------------------------------------------------------------------------
    const zlibConstants = Object.freeze({
        Z_NO_FLUSH: 0,
        Z_PARTIAL_FLUSH: 1,
        Z_SYNC_FLUSH: 2,
        Z_FULL_FLUSH: 3,
        Z_FINISH: 4,
        Z_BLOCK: 5,
        Z_OK: 0,
        Z_STREAM_END: 1,
        Z_NEED_DICT: 2,
        Z_ERRNO: -1,
        Z_STREAM_ERROR: -2,
        Z_DATA_ERROR: -3,
        Z_MEM_ERROR: -4,
        Z_BUF_ERROR: -5,
        Z_VERSION_ERROR: -6,
        Z_NO_COMPRESSION: 0,
        Z_BEST_SPEED: 1,
        Z_BEST_COMPRESSION: 9,
        Z_DEFAULT_COMPRESSION: -1,
        Z_FILTERED: 1,
        Z_HUFFMAN_ONLY: 2,
        Z_RLE: 3,
        Z_FIXED: 4,
        Z_DEFAULT_STRATEGY: 0,
        Z_DEFAULT_WINDOWBITS: 15,
        Z_MIN_WINDOWBITS: 8,
        Z_MAX_WINDOWBITS: 15,
        Z_DEFAULT_CHUNK: 16384,
        Z_MIN_CHUNK: 64,
        Z_MAX_CHUNK: Infinity,
        Z_DEFAULT_MEMLEVEL: 8,
        Z_MIN_MEMLEVEL: 1,
        Z_MAX_MEMLEVEL: 9,
        Z_DEFAULT_LEVEL: -1,
        Z_MIN_LEVEL: -1,
        Z_MAX_LEVEL: 9,
        BROTLI_OPERATION_PROCESS: 0,
        BROTLI_OPERATION_FLUSH: 1,
        BROTLI_OPERATION_FINISH: 2,
        BROTLI_OPERATION_EMIT_METADATA: 3,
        BROTLI_PARAM_MODE: 0,
        BROTLI_MODE_GENERIC: 0,
        BROTLI_MODE_TEXT: 1,
        BROTLI_MODE_FONT: 2,
        BROTLI_PARAM_QUALITY: 1,
        BROTLI_MIN_QUALITY: 0,
        BROTLI_MAX_QUALITY: 11,
        BROTLI_DEFAULT_QUALITY: 11,
        BROTLI_PARAM_LGWIN: 2,
        BROTLI_MIN_WINDOW_BITS: 10,
        BROTLI_MAX_WINDOW_BITS: 24,
        BROTLI_DEFAULT_WINDOW: 22,
        BROTLI_PARAM_SIZE_HINT: 5,
        ZSTD_CLEVEL_DEFAULT: 3,
        ZSTD_c_compressionLevel: 100,
        ZSTD_c_windowLog: 101,
        ZSTD_c_hashLog: 102,
        ZSTD_c_chainLog: 103,
        ZSTD_c_searchLog: 104,
        ZSTD_c_minMatch: 105,
        ZSTD_c_targetLength: 106,
        ZSTD_c_strategy: 107,
        ZSTD_c_enableLongDistanceMatching: 160,
        ZSTD_c_ldmHashLog: 161,
        ZSTD_c_ldmMinMatch: 162,
        ZSTD_c_ldmBucketSizeLog: 163,
        ZSTD_c_ldmHashRateLog: 164,
        ZSTD_c_contentSizeFlag: 200,
        ZSTD_c_checksumFlag: 201,
        ZSTD_c_dictIDFlag: 202,
        ZSTD_c_nbWorkers: 400,
        ZSTD_c_jobSize: 401,
        ZSTD_c_overlapLog: 402,
        ZSTD_d_windowLogMax: 100,
        ZSTD_fast: 1,
        ZSTD_dfast: 2,
        ZSTD_greedy: 3,
        ZSTD_lazy: 4,
        ZSTD_lazy2: 5,
        ZSTD_btlazy2: 6,
        ZSTD_btopt: 7,
        ZSTD_btultra: 8,
        ZSTD_btultra2: 9,
        ZSTD_error_no_error: 0,
        ZSTD_error_GENERIC: 1,
        ZSTD_error_prefix_unknown: 10,
        ZSTD_error_version_unsupported: 12,
        ZSTD_error_frameParameter_unsupported: 14,
        ZSTD_error_frameParameter_windowTooLarge: 16,
        ZSTD_error_corruption_detected: 20,
        ZSTD_error_checksum_wrong: 22,
        ZSTD_error_dictionary_corrupted: 30,
        ZSTD_error_dictionary_wrong: 32,
        ZSTD_error_dictionaryCreation_failed: 34,
        ZSTD_error_parameter_unsupported: 40,
        ZSTD_error_parameter_outOfBound: 42,
        ZSTD_error_tableLog_tooLarge: 44,
        ZSTD_error_maxSymbolValue_tooLarge: 46,
        ZSTD_error_maxSymbolValue_tooSmall: 48,
        ZSTD_error_stage_wrong: 60,
        ZSTD_error_init_missing: 62,
        ZSTD_error_memory_allocation: 64,
        ZSTD_error_workSpace_tooSmall: 66,
        ZSTD_error_dstSize_tooSmall: 70,
        ZSTD_error_srcSize_wrong: 72,
        ZSTD_error_noForwardProgress_destFull: 80,
        ZSTD_error_noForwardProgress_inputEmpty: 82,
    });

    function parseZlibOptions(options, isCompress) {
        if (options === undefined || options === null) {
            return { arg: undefined, info: false };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = Boolean(ownOpt(options, "info"));
        let maxOutput;
        const maxOut = ownOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a non-negative integer");
            }
            maxOutput = maxOut;
        }
        if (isCompress) {
            const level = ownOpt(options, "level");
            if (level === undefined || level === null || level === -1) {
                return { arg: undefined, info, maxOutput };
            }
            if (typeof level !== "number" || !numberIsInteger(level) || level < 0 || level > 9) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be -1 or an integer in 0..=9");
            }
            return { arg: level, info, maxOutput };
        }
        return { arg: maxOutput, info, maxOutput };
    }

    function formatZlibResult(bytes, info) {
        const buf = toBuffer(bytes);
        return info ? { buffer: buf, engine: {} } : buf;
    }

    function makeZlibSyncFn(hostSyncFn, isCompress) {
        return function zlibSync(buf, options) {
            const bytes = toBytes(buf, "utf8");
            const parsed = parseZlibOptions(options, isCompress);
            return formatZlibResult(hostSyncFn(bytes, parsed.arg), parsed.info);
        };
    }

    const gzipSyncFn = makeZlibSyncFn((b, arg) => host.zlibGzipSync(b, arg), true);
    const gunzipSyncFn = makeZlibSyncFn((b, arg) => host.zlibGunzipSync(b, arg), false);
    const deflateSyncFn = makeZlibSyncFn((b, arg) => host.zlibDeflateSync(b, arg), true);
    const inflateSyncFn = makeZlibSyncFn((b, arg) => host.zlibInflateSync(b, arg), false);
    const deflateRawSyncFn = makeZlibSyncFn((b, arg) => host.zlibDeflateRawSync(b, arg), true);
    const inflateRawSyncFn = makeZlibSyncFn((b, arg) => host.zlibInflateRawSync(b, arg), false);
    const unzipSyncFn = makeZlibSyncFn((b, arg) => host.zlibUnzipSync(b, arg), false);

    function readBoundedInt(value, name, min, max) {
        if (typeof value !== "number" || !numberIsInteger(value) || value < min || value > max) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", name + " must be an integer in " + min + "..=" + max);
        }
        return value;
    }

    function parseBrotliOptions(options) {
        if (options === undefined || options === null) {
            return { quality: undefined, lgwin: undefined, maxOutput: undefined, info: false };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = Boolean(ownOpt(options, "info"));
        let maxOutput;
        const maxOut = ownOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a non-negative integer");
            }
            maxOutput = maxOut;
        }
        let quality;
        let lgwin;
        const params = ownOpt(options, "params");
        if (params !== undefined && params !== null) {
            if (
                typeof params !== "object"
                || arrayIsArray(params)
                || ArrayBuffer.isView(params)
                || params instanceof ArrayBuffer
                || (typeof SharedArrayBuffer === "function" && params instanceof SharedArrayBuffer)
            ) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "params must be an object");
            }
            const q = ownOpt(params, zlibConstants.BROTLI_PARAM_QUALITY);
            if (q !== undefined && q !== null) {
                quality = readBoundedInt(q, "BROTLI_PARAM_QUALITY", zlibConstants.BROTLI_MIN_QUALITY, zlibConstants.BROTLI_MAX_QUALITY);
            }
            const win = ownOpt(params, zlibConstants.BROTLI_PARAM_LGWIN);
            if (win !== undefined && win !== null) {
                lgwin = readBoundedInt(win, "BROTLI_PARAM_LGWIN", zlibConstants.BROTLI_MIN_WINDOW_BITS, zlibConstants.BROTLI_MAX_WINDOW_BITS);
            }
        }
        return { quality, lgwin, maxOutput, info };
    }

    function brotliCompressSyncFn(buf, options) {
        const bytes = toBytes(buf, "utf8");
        const parsed = parseBrotliOptions(options);
        return formatZlibResult(host.zlibBrotliCompressSync(bytes, parsed.quality, parsed.lgwin), parsed.info);
    }

    function brotliDecompressSyncFn(buf, options) {
        const bytes = toBytes(buf, "utf8");
        const parsed = parseBrotliOptions(options);
        return formatZlibResult(host.zlibBrotliDecompressSync(bytes, parsed.maxOutput), parsed.info);
    }

    function parseZstdOptions(options, isCompress) {
        if (options === undefined || options === null) {
            return { level: undefined, windowLogMax: undefined, maxOutput: undefined, info: false };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = Boolean(ownOpt(options, "info"));
        let maxOutput;
        const maxOut = ownOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a non-negative integer");
            }
            maxOutput = maxOut;
        }
        let level;
        let windowLogMax;
        const params = ownOpt(options, "params");
        if (params !== undefined && params !== null) {
            if (
                typeof params !== "object"
                || arrayIsArray(params)
                || ArrayBuffer.isView(params)
                || params instanceof ArrayBuffer
                || (typeof SharedArrayBuffer === "function" && params instanceof SharedArrayBuffer)
            ) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "params must be an object");
            }
            // ZSTD_c_compressionLevel and ZSTD_d_windowLogMax are both 100.
            // Only the parameter for this direction is meaningful.
            if (isCompress) {
                const rawLevel = ownOpt(params, zlibConstants.ZSTD_c_compressionLevel);
                if (rawLevel !== undefined && rawLevel !== null) {
                    level = readBoundedInt(rawLevel, "ZSTD_c_compressionLevel", 0, 22);
                }
            } else {
                const rawWindow = ownOpt(params, zlibConstants.ZSTD_d_windowLogMax);
                if (rawWindow !== undefined && rawWindow !== null) {
                    windowLogMax = readBoundedInt(rawWindow, "ZSTD_d_windowLogMax", 10, 31);
                }
            }
        }
        if (windowLogMax !== undefined) {
            const cap = maxOutput === undefined ? 64 * 1024 * 1024 : maxOutput;
            const windowBytes = windowLogMax >= 31 ? Number.POSITIVE_INFINITY : 2 ** windowLogMax;
            // Reject before the host allocates a decoder window. A log above 27,
            // or a window larger than maxOutputLength, fails closed.
            if (windowLogMax > 27 || windowBytes > cap) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "ZSTD_d_windowLogMax exceeds maxOutputLength",
                );
            }
        }
        return { level, windowLogMax, maxOutput, info };
    }

    function zstdCompressSyncFn(buf, options) {
        const bytes = toBytes(buf, "utf8");
        const parsed = parseZstdOptions(options, true);
        return formatZlibResult(host.zlibZstdCompressSync(bytes, parsed.level), parsed.info);
    }

    function zstdDecompressSyncFn(buf, options) {
        const bytes = toBytes(buf, "utf8");
        const parsed = parseZstdOptions(options, false);
        return formatZlibResult(host.zlibZstdDecompressSync(bytes, parsed.maxOutput, parsed.windowLogMax), parsed.info);
    }

    function crc32Fn(data, value) {
        const bytes = toBytes(data, "utf8");
        let init;
        if (value !== undefined) {
            if (typeof value !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"value\" argument must be of type number");
            }
            if (!numberIsInteger(value) || value < 0 || value > 0xffffffff) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "value must be an unsigned 32-bit integer");
            }
            init = value;
        }
        return host.zlibCrc32(bytes, init);
    }

    const zlibCodes = Object.freeze({
        Z_OK: 0,
        Z_STREAM_END: 1,
        Z_NEED_DICT: 2,
        Z_ERRNO: -1,
        Z_STREAM_ERROR: -2,
        Z_DATA_ERROR: -3,
        Z_MEM_ERROR: -4,
        Z_BUF_ERROR: -5,
        Z_VERSION_ERROR: -6,
        "0": "Z_OK",
        "1": "Z_STREAM_END",
        "2": "Z_NEED_DICT",
        "-1": "Z_ERRNO",
        "-2": "Z_STREAM_ERROR",
        "-3": "Z_DATA_ERROR",
        "-4": "Z_MEM_ERROR",
        "-5": "Z_BUF_ERROR",
        "-6": "Z_VERSION_ERROR",
    });

    const zlibFields = {
        gzipSync: gzipSyncFn,
        gunzipSync: gunzipSyncFn,
        deflateSync: deflateSyncFn,
        inflateSync: inflateSyncFn,
        deflateRawSync: deflateRawSyncFn,
        inflateRawSync: inflateRawSyncFn,
        unzipSync: unzipSyncFn,
        brotliCompressSync: brotliCompressSyncFn,
        brotliDecompressSync: brotliDecompressSyncFn,
        zstdCompressSync: zstdCompressSyncFn,
        zstdDecompressSync: zstdDecompressSyncFn,
        crc32: crc32Fn,
        constants: zlibConstants,
        codes: zlibCodes,
    };

    if (hasAsyncZlib) {
        const MAX_ZLIB_STREAM_BYTES = 64 * 1024 * 1024;
        const acceptedFlushKinds = new Set([
            zlibConstants.Z_NO_FLUSH,
            zlibConstants.Z_PARTIAL_FLUSH,
            zlibConstants.Z_SYNC_FLUSH,
            zlibConstants.Z_FULL_FLUSH,
            zlibConstants.Z_FINISH,
            zlibConstants.Z_BLOCK,
            zlibConstants.BROTLI_OPERATION_PROCESS,
            zlibConstants.BROTLI_OPERATION_FLUSH,
            zlibConstants.BROTLI_OPERATION_FINISH,
            zlibConstants.BROTLI_OPERATION_EMIT_METADATA,
        ]);

        function isAcceptedFlushKind(kind) {
            return typeof kind === "number" && numberIsInteger(kind) && acceptedFlushKinds.has(kind);
        }

        // Invoke `callback` from `scheduleMicrotask` (preferring `queueMicrotask`),
        // never from the codec promise's rejection handler. A throw inside the
        // user callback is an uncaught exception in that job and must not be
        // caught and delivered again as a zlib error.
        function scheduleZlibCallback(callback, err, value, passValue) {
            scheduleMicrotask(() => {
                if (passValue) callback(err, value);
                else if (err) callback(err);
                else callback();
            });
        }

        class ZlibTransformStream extends Transform {
            constructor(kind, options, isCompress) {
                super(options);
                this._kind = kind;
                this._isCompress = isCompress;
                this._id = null;
                this.bytesWritten = 0;
                const isZstd = kind === "zstdCompress" || kind === "zstdDecompress";
                const parsed = kind === "brotliCompress" || kind === "brotliDecompress"
                    ? parseBrotliOptions(options)
                    : isZstd
                        ? parseZstdOptions(options, isCompress)
                        : parseZlibOptions(options, isCompress);
                this._level = isCompress ? parsed.arg : undefined;
                this._quality = parsed.quality;
                this._lgwin = parsed.lgwin;
                this._maxOutput = parsed.maxOutput;
                if (kind === "brotliCompress" || kind === "brotliDecompress") {
                    this._level = undefined;
                }
                if (isZstd) {
                    this._level = parsed.level;
                    this._quality = undefined;
                    this._lgwin = parsed.windowLogMax;
                    this._maxOutput = parsed.maxOutput;
                }
                this._id = host.zlibStreamCreate(kind, this._level, this._quality, this._lgwin, this._maxOutput);
            }
            _release(id) {
                if (id == null) return;
                try {
                    host.zlibStreamDestroy(id);
                } catch (_err) {
                    // Destroy is idempotent; a raced finish already dropped the handle.
                }
            }
            _transform(chunk, encoding, callback) {
                const id = this._id;
                let bytes;
                try {
                    bytes = toBytes(chunk, encoding);
                } catch (err) {
                    this._id = null;
                    this._release(id);
                    callback(err);
                    return;
                }
                if (this.bytesWritten + bytes.length > MAX_ZLIB_STREAM_BYTES) {
                    this._id = null;
                    this._release(id);
                    callback(makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        `Zlib stream input exceeds maximum (${MAX_ZLIB_STREAM_BYTES} bytes)`,
                    ));
                    return;
                }
                let out;
                try {
                    out = host.zlibStreamWrite(id, bytes);
                } catch (err) {
                    this._id = null;
                    this._release(id);
                    callback(err);
                    return;
                }
                this.bytesWritten += bytes.length;
                if (out && out.length > 0) {
                    this.push(toBuffer(out));
                }
                callback(null);
            }
            _flush(callback) {
                const id = this._id;
                this._id = null;
                if (id == null) {
                    callback(null);
                    return;
                }
                try {
                    const out = host.zlibStreamFinish(id);
                    if (out && out.length > 0) {
                        this.push(toBuffer(out));
                    }
                    callback(null);
                } catch (err) {
                    this._release(id);
                    callback(err);
                }
            }
            _destroy(err, callback) {
                const id = this._id;
                this._id = null;
                this._release(id);
                callback(err);
            }
            flush(kindOrCb, maybeCb) {
                let kind = kindOrCb;
                let cb = maybeCb;
                if (typeof kindOrCb === "function") {
                    cb = kindOrCb;
                    kind = undefined;
                }
                if (cb !== undefined && typeof cb !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                if (kind !== undefined && kind !== null) {
                    if (typeof kind !== "number") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flush kind must be a number");
                    }
                    if (!isAcceptedFlushKind(kind)) {
                        throw makeNodeError(
                            makeRangeError,
                            "ERR_OUT_OF_RANGE",
                            "flush kind must be a zlib or brotli flush constant",
                        );
                    }
                }
                const fail = (err) => {
                    if (typeof cb === "function") {
                        scheduleZlibCallback(cb, err, undefined, false);
                    } else {
                        scheduleMicrotask(() => this.emit("error", err));
                    }
                };
                if (typeof host.zlibStreamFlush !== "function") {
                    fail(makeNodeError(makeError, "ERR_UNSUPPORTED", "zlib stream flush is not supported"));
                    return;
                }
                if (this.destroyed || this.writableEnded || this.errored || this._id == null) {
                    fail(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "zlib stream is closed"));
                    return;
                }
                const id = this._id;
                let out;
                try {
                    out = host.zlibStreamFlush(id);
                } catch (err) {
                    this._id = null;
                    this._release(id);
                    fail(err);
                    return;
                }
                if (out && out.length > 0) {
                    this.push(toBuffer(out));
                }
                if (typeof cb === "function") {
                    scheduleZlibCallback(cb, null, undefined, false);
                }
            }
            close(cb) {
                this.destroy();
                if (typeof cb === "function") scheduleMicrotask(() => cb(null));
            }
        }

        function makeZlibAsyncFn(getAsyncFn, getSyncFn, isCompress) {
            return function zlibAsync(buf, optsOrCb, maybeCb) {
                let options = optsOrCb;
                let callback = maybeCb;
                if (typeof optsOrCb === "function") {
                    callback = optsOrCb;
                    options = undefined;
                }
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                const bytes = toBytes(buf, "utf8");
                const parsed = parseZlibOptions(options, isCompress);
                const asyncFn = getAsyncFn();
                const promise = typeof asyncFn === "function"
                    ? asyncFn(bytes, parsed.arg)
                    : Promise.resolve().then(() => getSyncFn()(bytes, parsed.arg));
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                promise.then(
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info));
                        } catch (err) {
                            deliver(err);
                        }
                    },
                    (err) => deliver(err),
                );
            };
        }

        function makeBrotliAsyncFn(getAsyncFn, isCompress) {
            return function brotliAsync(buf, optsOrCb, maybeCb) {
                let options = optsOrCb;
                let callback = maybeCb;
                if (typeof optsOrCb === "function") {
                    callback = optsOrCb;
                    options = undefined;
                }
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                const bytes = toBytes(buf, "utf8");
                const parsed = parseBrotliOptions(options);
                const promise = isCompress
                    ? getAsyncFn()(bytes, parsed.quality, parsed.lgwin)
                    : getAsyncFn()(bytes, parsed.maxOutput);
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                promise.then(
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info));
                        } catch (err) {
                            deliver(err);
                        }
                    },
                    (err) => deliver(err),
                );
            };
        }

        zlibFields.gzip = makeZlibAsyncFn(() => host.zlibGzipAsync, () => host.zlibGzipSync, true);
        zlibFields.gunzip = makeZlibAsyncFn(() => host.zlibGunzipAsync, () => host.zlibGunzipSync, false);
        zlibFields.deflate = makeZlibAsyncFn(() => host.zlibDeflateAsync, () => host.zlibDeflateSync, true);
        zlibFields.inflate = makeZlibAsyncFn(() => host.zlibInflateAsync, () => host.zlibInflateSync, false);
        zlibFields.deflateRaw = makeZlibAsyncFn(() => host.zlibDeflateRawAsync, () => host.zlibDeflateRawSync, true);
        zlibFields.inflateRaw = makeZlibAsyncFn(() => host.zlibInflateRawAsync, () => host.zlibInflateRawSync, false);
        zlibFields.unzip = makeZlibAsyncFn(() => host.zlibUnzipAsync, () => host.zlibUnzipSync, false);

        zlibFields.brotliCompress = makeBrotliAsyncFn(() => host.zlibBrotliCompressAsync, true);
        zlibFields.brotliDecompress = makeBrotliAsyncFn(() => host.zlibBrotliDecompressAsync, false);
        function makeZstdAsyncFn(getAsyncFn, isCompress) {
            return function zstdAsync(buf, optsOrCb, maybeCb) {
                let options = optsOrCb;
                let callback = maybeCb;
                if (typeof optsOrCb === "function") {
                    callback = optsOrCb;
                    options = undefined;
                }
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                const bytes = toBytes(buf, "utf8");
                const parsed = parseZstdOptions(options, isCompress);
                const promise = isCompress
                    ? getAsyncFn()(bytes, parsed.level)
                    : getAsyncFn()(bytes, parsed.maxOutput, parsed.windowLogMax);
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                promise.then(
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info));
                        } catch (err) {
                            deliver(err);
                        }
                    },
                    (err) => deliver(err),
                );
            };
        }
        zlibFields.zstdCompress = makeZstdAsyncFn(() => host.zlibZstdCompressAsync, true);
        zlibFields.zstdDecompress = makeZstdAsyncFn(() => host.zlibZstdDecompressAsync, false);
        zlibFields.createGzip = (opts) => new ZlibTransformStream("gzip", opts, true);
        zlibFields.createGunzip = (opts) => new ZlibTransformStream("gunzip", opts, false);
        zlibFields.createDeflate = (opts) => new ZlibTransformStream("deflate", opts, true);
        zlibFields.createInflate = (opts) => new ZlibTransformStream("inflate", opts, false);
        zlibFields.createDeflateRaw = (opts) => new ZlibTransformStream("deflateRaw", opts, true);
        zlibFields.createInflateRaw = (opts) => new ZlibTransformStream("inflateRaw", opts, false);
        zlibFields.createUnzip = (opts) => new ZlibTransformStream("unzip", opts, false);
        zlibFields.createBrotliCompress = (opts) => new ZlibTransformStream("brotliCompress", opts, true);
        zlibFields.createBrotliDecompress = (opts) => new ZlibTransformStream("brotliDecompress", opts, false);
        zlibFields.createZstdCompress = (opts) => new ZlibTransformStream("zstdCompress", opts, true);
        zlibFields.createZstdDecompress = (opts) => new ZlibTransformStream("zstdDecompress", opts, false);
    }

    const zlibMod = Object.freeze(zlibFields);
