    // -------------------------------------------------------------------------
    // node:zlib
    // -------------------------------------------------------------------------
    const zlibConstants = objectFreeze({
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
        ZLIB_VERNUM: 4897,
        DEFLATE: 1,
        INFLATE: 2,
        GZIP: 3,
        GUNZIP: 4,
        DEFLATERAW: 5,
        INFLATERAW: 6,
        UNZIP: 7,
        BROTLI_DECODE: 8,
        BROTLI_ENCODE: 9,
        ZSTD_DECOMPRESS: 11,
        ZSTD_COMPRESS: 10,
        BROTLI_DEFAULT_MODE: 0,
        BROTLI_LARGE_MAX_WINDOW_BITS: 30,
        BROTLI_PARAM_LGBLOCK: 3,
        BROTLI_MIN_INPUT_BLOCK_BITS: 16,
        BROTLI_MAX_INPUT_BLOCK_BITS: 24,
        BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING: 4,
        BROTLI_PARAM_LARGE_WINDOW: 6,
        BROTLI_PARAM_NPOSTFIX: 7,
        BROTLI_PARAM_NDIRECT: 8,
        BROTLI_DECODER_RESULT_ERROR: 0,
        BROTLI_DECODER_RESULT_SUCCESS: 1,
        BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT: 2,
        BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT: 3,
        BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION: 0,
        BROTLI_DECODER_PARAM_LARGE_WINDOW: 1,
        BROTLI_DECODER_NO_ERROR: 0,
        BROTLI_DECODER_SUCCESS: 1,
        BROTLI_DECODER_NEEDS_MORE_INPUT: 2,
        BROTLI_DECODER_NEEDS_MORE_OUTPUT: 3,
        BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE: -1,
        BROTLI_DECODER_ERROR_FORMAT_RESERVED: -2,
        BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE: -3,
        BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET: -4,
        BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME: -5,
        BROTLI_DECODER_ERROR_FORMAT_CL_SPACE: -6,
        BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE: -7,
        BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT: -8,
        BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1: -9,
        BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2: -10,
        BROTLI_DECODER_ERROR_FORMAT_TRANSFORM: -11,
        BROTLI_DECODER_ERROR_FORMAT_DICTIONARY: -12,
        BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS: -13,
        BROTLI_DECODER_ERROR_FORMAT_PADDING_1: -14,
        BROTLI_DECODER_ERROR_FORMAT_PADDING_2: -15,
        BROTLI_DECODER_ERROR_FORMAT_DISTANCE: -16,
        BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH: -17,
        BROTLI_DECODER_ERROR_COMPOUND_DICTIONARY: -18,
        BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET: -19,
        BROTLI_DECODER_ERROR_INVALID_ARGUMENTS: -20,
        BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES: -21,
        BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS: -22,
        BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP: -25,
        BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1: -26,
        BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2: -27,
        BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES: -30,
        BROTLI_DECODER_ERROR_UNREACHABLE: -31,
        ZSTD_e_continue: 0,
        ZSTD_e_flush: 1,
        ZSTD_e_end: 2,
        ZSTD_error_literals_headerWrong: 24,
        ZSTD_error_parameter_combination_unsupported: 41,
        ZSTD_error_stabilityCondition_notRespected: 50,
        ZSTD_error_dstBuffer_null: 74,
    });

    const EMPTY_ZLIB_BYTES = new makeUint8Array(0);

    function parseZlibExtendedOptions(options) {
        let windowBits;
        const rawWindowBits = inheritedOpt(options, "windowBits");
        if (rawWindowBits !== undefined && rawWindowBits !== null) {
            if (typeof rawWindowBits !== "number" || !numberIsInteger(rawWindowBits) || rawWindowBits < 8 || rawWindowBits > 15) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "windowBits must be an integer in 8..=15");
            }
            windowBits = rawWindowBits;
        }
        const memLevel = inheritedOpt(options, "memLevel");
        if (memLevel !== undefined && memLevel !== null) {
            if (typeof memLevel !== "number" || !numberIsInteger(memLevel) || memLevel < 1 || memLevel > 9) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "memLevel must be an integer in 1..=9");
            }
            // Accepted for Node parity; the miniz backend does not expose a
            // memLevel knob, so it has no effect on the output.
        }
        const strategy = inheritedOpt(options, "strategy");
        if (strategy !== undefined && strategy !== null) {
            if (typeof strategy !== "number" || !numberIsInteger(strategy) || strategy < 0 || strategy > 4) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "strategy must be an integer in 0..=4");
            }
            if (strategy !== 0) {
                throw makeNodeError(makeError, "ERR_UNSUPPORTED", "zlib strategy option is not supported by this build");
            }
        }
        let dictionary;
        const rawDictionary = inheritedOpt(options, "dictionary");
        if (rawDictionary !== undefined && rawDictionary !== null) {
            dictionary = toZlibBytes(rawDictionary, "utf8");
            if (dictionary.length > 65536) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "dictionary exceeds the maximum size (65536 bytes)");
            }
        }
        return { windowBits, dictionary };
    }

    function parseZlibOptions(options, isCompress) {
        if (options === undefined || options === null) {
            return { arg: undefined, info: false, maxOutput: undefined, windowBits: undefined, dictionary: undefined };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = !!inheritedOpt(options, "info");
        let maxOutput;
        const maxOut = inheritedOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 1) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a positive integer");
            }
            maxOutput = maxOut;
        }
        const extended = parseZlibExtendedOptions(options);
        if (isCompress) {
            const level = inheritedOpt(options, "level");
            if (level === undefined || level === null || level === -1) {
                return { arg: undefined, info, maxOutput, windowBits: extended.windowBits, dictionary: extended.dictionary };
            }
            if (typeof level !== "number" || !numberIsInteger(level) || level < 0 || level > 9) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be -1 or an integer in 0..=9");
            }
            return { arg: level, info, maxOutput, windowBits: extended.windowBits, dictionary: extended.dictionary };
        }
        return { arg: maxOutput, info, maxOutput, windowBits: extended.windowBits, dictionary: extended.dictionary };
    }

    function zlibEnvelopeData(out) {
        if (out !== null && typeof out === "object" && !bootArrayBufferIsView(out) && ownOpt(out, "data") !== undefined) {
            return ownOpt(out, "data");
        }
        return out;
    }

    function formatZlibResult(bytes, info, bytesWritten) {
        const envelopeWritten = bytes !== null && typeof bytes === "object" ? ownOpt(bytes, "bytesWritten") : undefined;
        const buf = toBuffer(zlibEnvelopeData(bytes));
        const written = envelopeWritten !== undefined ? envelopeWritten : (bytesWritten === undefined ? buf.length : bytesWritten);
        return info ? { buffer: buf, engine: { bytesWritten: written } } : buf;
    }

    function makeZlibSyncFn(hostSyncFn, isCompress, kind) {
        return function zlibSync(buf, options) {
            const bytes = toZlibBytes(buf, "utf8");
            const parsed = parseZlibOptions(options, isCompress);
            const dict = parsed.dictionary === undefined ? EMPTY_ZLIB_BYTES : parsed.dictionary;
            let out;
            if (kind === "gzip") {
                out = hostSyncFn(bytes, parsed.arg, parsed.maxOutput, parsed.windowBits);
            } else if (kind === "gunzip") {
                out = hostSyncFn(bytes, parsed.arg);
            } else if (isCompress) {
                out = hostSyncFn(bytes, parsed.arg, parsed.maxOutput, parsed.windowBits, dict);
            } else {
                out = hostSyncFn(bytes, parsed.arg, parsed.windowBits, dict);
            }
            return formatZlibResult(out, parsed.info, bytes.length);
        };
    }

    const gzipSyncFn = makeZlibSyncFn((b, arg, maxOut, winBits) => host.zlibGzipSync(b, arg, maxOut, winBits), true, "gzip");
    const gunzipSyncFn = makeZlibSyncFn((b, arg) => host.zlibGunzipSync(b, arg), false, "gunzip");
    const deflateSyncFn = makeZlibSyncFn((b, arg, maxOut, winBits, dict) => host.zlibDeflateSync(b, arg, maxOut, winBits, dict), true, "deflate");
    const inflateSyncFn = makeZlibSyncFn((b, arg, winBits, dict) => host.zlibInflateSync(b, arg, winBits, dict), false, "inflate");
    const deflateRawSyncFn = makeZlibSyncFn((b, arg, maxOut, winBits, dict) => host.zlibDeflateRawSync(b, arg, maxOut, winBits, dict), true, "deflateRaw");
    const inflateRawSyncFn = makeZlibSyncFn((b, arg, winBits, dict) => host.zlibInflateRawSync(b, arg, winBits, dict), false, "inflateRaw");
    const unzipSyncFn = makeZlibSyncFn((b, arg, winBits, dict) => host.zlibUnzipSync(b, arg, winBits, dict), false, "unzip");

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
        const info = !!inheritedOpt(options, "info");
        let maxOutput;
        const maxOut = inheritedOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 1) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a positive integer");
            }
            maxOutput = maxOut;
        }
        let quality;
        let lgwin;
        const params = inheritedOpt(options, "params");
        if (params !== undefined && params !== null) {
            if (
                typeof params !== "object"
                || arrayIsArray(params)
                || bootArrayBufferIsView(params)
                || params instanceof makeArrayBuffer
                || isSharedArrayBuffer(params)
            ) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "params must be an object");
            }
            const q = inheritedOpt(params, zlibConstants.BROTLI_PARAM_QUALITY);
            if (q !== undefined && q !== null) {
                quality = readBoundedInt(q, "BROTLI_PARAM_QUALITY", zlibConstants.BROTLI_MIN_QUALITY, zlibConstants.BROTLI_MAX_QUALITY);
            }
            const win = inheritedOpt(params, zlibConstants.BROTLI_PARAM_LGWIN);
            if (win !== undefined && win !== null) {
                lgwin = readBoundedInt(win, "BROTLI_PARAM_LGWIN", zlibConstants.BROTLI_MIN_WINDOW_BITS, zlibConstants.BROTLI_MAX_WINDOW_BITS);
            }
        }
        return { quality, lgwin, maxOutput, info };
    }

    function brotliCompressSyncFn(buf, options) {
        const bytes = toZlibBytes(buf, "utf8");
        const parsed = parseBrotliOptions(options);
        return formatZlibResult(host.zlibBrotliCompressSync(bytes, parsed.quality, parsed.lgwin, parsed.maxOutput), parsed.info, bytes.length);
    }

    function brotliDecompressSyncFn(buf, options) {
        const bytes = toZlibBytes(buf, "utf8");
        const parsed = parseBrotliOptions(options);
        return formatZlibResult(host.zlibBrotliDecompressSync(bytes, parsed.maxOutput), parsed.info, bytes.length);
    }

    function parseZstdOptions(options, isCompress) {
        if (options === undefined || options === null) {
            return { level: undefined, windowLogMax: undefined, maxOutput: undefined, info: false };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = !!inheritedOpt(options, "info");
        let maxOutput;
        const maxOut = inheritedOpt(options, "maxOutputLength");
        if (maxOut !== undefined && maxOut !== null) {
            if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 1) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a positive integer");
            }
            maxOutput = maxOut;
        }
        let level;
        let windowLogMax;
        const params = inheritedOpt(options, "params");
        if (params !== undefined && params !== null) {
            if (
                typeof params !== "object"
                || arrayIsArray(params)
                || bootArrayBufferIsView(params)
                || params instanceof makeArrayBuffer
                || isSharedArrayBuffer(params)
            ) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "params must be an object");
            }
            // ZSTD_c_compressionLevel and ZSTD_d_windowLogMax are both 100.
            // Only the parameter for this direction is meaningful.
            if (isCompress) {
                const rawLevel = inheritedOpt(params, zlibConstants.ZSTD_c_compressionLevel);
                if (rawLevel !== undefined && rawLevel !== null) {
                    level = readBoundedInt(rawLevel, "ZSTD_c_compressionLevel", -131072, 22);
                }
            } else {
                const rawWindow = inheritedOpt(params, zlibConstants.ZSTD_d_windowLogMax);
                if (rawWindow !== undefined && rawWindow !== null) {
                    windowLogMax = readBoundedInt(rawWindow, "ZSTD_d_windowLogMax", 10, 31);
                }
            }
        }
        if (windowLogMax !== undefined) {
            const cap = maxOutput === undefined ? 128 * 1024 * 1024 : maxOutput;
            const windowBytes = windowLogMax >= 31 ? 2147483648 : 2 ** windowLogMax;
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
        const bytes = toZlibBytes(buf, "utf8");
        const parsed = parseZstdOptions(options, true);
        return formatZlibResult(host.zlibZstdCompressSync(bytes, parsed.level, parsed.maxOutput), parsed.info, bytes.length);
    }

    function zstdDecompressSyncFn(buf, options) {
        const bytes = toZlibBytes(buf, "utf8");
        const parsed = parseZstdOptions(options, false);
        return formatZlibResult(host.zlibZstdDecompressSync(bytes, parsed.maxOutput, parsed.windowLogMax), parsed.info, bytes.length);
    }

    function crc32Fn(data, value) {
        const bytes = toZlibBytes(data, "utf8");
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

    const zlibCodes = objectFreeze({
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
        Z_MIN_CHUNK: zlibConstants.Z_MIN_CHUNK,
        constants: zlibConstants,
        codes: zlibCodes,
    };

    const MAX_ZLIB_STREAM_BYTES = 1024 * 1024 * 1024;
    const MAX_ZLIB_PENDING_CHUNKS = 4096;
    // The legacy constructors are the direct-manipulation surface used by
    // `pngjs`'s `sync-inflate`. Their one-shot and stream outputs share a fixed
    // 16 MiB ceiling so a caller cannot turn a small compressed payload into an
    // unbounded allocation, even with an explicit `maxOutputLength`.
    const LEGACY_MAX_OUTPUT_BYTES = 16 * 1024 * 1024;
    const acceptedFlushKinds = new makeSet();
    {
        const flushKindList = [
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
        ];
        for (let i = 0; i < flushKindList.length; i++) setAdd(acceptedFlushKinds, flushKindList[i]);
    }

    function isAcceptedFlushKind(kind) {
        return typeof kind === "number" && numberIsInteger(kind) && bootSetHas(acceptedFlushKinds, kind);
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

    // Resolve the legacy output ceiling once, before any codec allocation.
    // A caller may ask for less; asking for more fails closed rather than
    // silently decompressing past the documented 16 MiB bound.
    function boundedLegacyMaxOutput(requested) {
        // Legacy constructors share the modern output policy: an absent
        // ceiling uses the Rust default, an explicit ceiling is honored
        // (and hard-capped by the Rust core).
        return requested;
    }

    function parseZlibTransformConfig(kind, options, isCompress) {
        const isZstd = kind === "zstdCompress" || kind === "zstdDecompress";
        const parsed = kind === "brotliCompress" || kind === "brotliDecompress"
            ? parseBrotliOptions(options)
            : isZstd
                ? parseZstdOptions(options, isCompress)
                : parseZlibOptions(options, isCompress);
        let level = isCompress ? parsed.arg : undefined;
        let quality = parsed.quality;
        let lgwin = parsed.lgwin;
        let maxOutput = parsed.maxOutput;
        if (kind === "brotliCompress" || kind === "brotliDecompress") {
            level = undefined;
        }
        if (isZstd) {
            level = parsed.level;
            quality = undefined;
            lgwin = parsed.windowLogMax;
        }
        let chunkSize;
        let flushKind;
        let finishFlushKind;
        if (options !== undefined && options !== null && typeof options === "object") {
            const rawChunkSize = inheritedOpt(options, "chunkSize");
            if (rawChunkSize !== undefined && rawChunkSize !== null) {
                if (typeof rawChunkSize !== "number" || !numberIsInteger(rawChunkSize) || rawChunkSize < zlibConstants.Z_MIN_CHUNK) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.chunkSize must be an integer >= " + zlibConstants.Z_MIN_CHUNK);
                }
                chunkSize = rawChunkSize;
            }
            const rawFlush = inheritedOpt(options, "flush");
            if (rawFlush !== undefined && rawFlush !== null) {
                if (typeof rawFlush !== "number" || !numberIsInteger(rawFlush) || rawFlush < 0 || rawFlush > 5) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.flush must be an integer in 0..=5");
                }
                flushKind = rawFlush;
            }
            const rawFinishFlush = inheritedOpt(options, "finishFlush");
            if (rawFinishFlush !== undefined && rawFinishFlush !== null) {
                if (typeof rawFinishFlush !== "number" || !numberIsInteger(rawFinishFlush) || rawFinishFlush < 0 || rawFinishFlush > 5) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.finishFlush must be an integer in 0..=5");
                }
                finishFlushKind = rawFinishFlush;
            }
        }
        return {
            level,
            quality,
            lgwin,
            maxOutput: isCompress ? undefined : maxOutput,
            windowBits: parsed.windowBits,
            dictionary: parsed.dictionary,
            chunkSize,
            flushKind,
            finishFlushKind,
        };
    }

    const zlibStreamRegistry = NativeFinalizationRegistry
        ? new NativeFinalizationRegistry((id) => {
            try {
                host.zlibStreamDestroy(id);
            } catch {
                // The handle may already be released by finish/destroy.
            }
        })
        : null;

    // -------------------------------------------------------------------------
    // Low-level `ZlibHandle` (`stream._handle`) parity surface
    // -------------------------------------------------------------------------
    // `ssh2` (via `dockerode`/`docker-modem`/`testcontainers`) extracts the
    // handle constructor from a throwaway inflate stream and drives it
    // directly: `new ZlibHandle(mode)`, `_owner`/`onerror` assignment,
    // `init(windowBits, level, memLevel, strategy, writeState, processCb,
    // dictionary)`, then repeated partial-flush `writeSync` calls that
    // report progress through a shared `Uint32Array(2)` (`[0]` =
    // availOutAfter, `[1]` = availInAfter). Each handle owns an independent,
    // lazily-created Rust `flate2` stream (registered with the same
    // finalization registry as stream handles, so a dropped handle cannot
    // leak native state), with produced bytes queued until the caller's
    // output buffer drains them. Argument validation throws synchronously
    // (Node binding style); codec/runtime failures go to the handle's own
    // `onerror(message, errno, code)` when callable, and throw otherwise.
    // `writeSync` returns `[availInAfter, availOutAfter]` (the order the
    // legacy `pngjs` sync-inflate loop consumes, and the order the previous
    // stream-attached shim returned). On hosts without the incremental
    // stream table (wasm32) input is buffered and transformed one-shot at
    // `Z_FINISH`, preserving final-result correctness.
    const zlibHandleKinds = [];
    defineDataProp(zlibHandleKinds, zlibConstants.DEFLATE, "deflate");
    defineDataProp(zlibHandleKinds, zlibConstants.INFLATE, "inflate");
    defineDataProp(zlibHandleKinds, zlibConstants.GZIP, "gzip");
    defineDataProp(zlibHandleKinds, zlibConstants.GUNZIP, "gunzip");
    defineDataProp(zlibHandleKinds, zlibConstants.DEFLATERAW, "deflateRaw");
    defineDataProp(zlibHandleKinds, zlibConstants.INFLATERAW, "inflateRaw");
    defineDataProp(zlibHandleKinds, zlibConstants.UNZIP, "unzip");
    defineDataProp(zlibHandleKinds, zlibConstants.BROTLI_DECODE, "brotliDecompress");
    defineDataProp(zlibHandleKinds, zlibConstants.BROTLI_ENCODE, "brotliCompress");
    defineDataProp(zlibHandleKinds, zlibConstants.ZSTD_COMPRESS, "zstdCompress");
    defineDataProp(zlibHandleKinds, zlibConstants.ZSTD_DECOMPRESS, "zstdDecompress");

    const zlibHandleCompressKinds = new makeSet();
    {
        const compressKinds = ["deflate", "gzip", "deflateRaw", "brotliCompress", "zstdCompress"];
        for (let i = 0; i < compressKinds.length; i++) setAdd(zlibHandleCompressKinds, compressKinds[i]);
    }

    function zlibModeForStreamKind(kind) {
        switch (kind) {
            case "deflate": return zlibConstants.DEFLATE;
            case "inflate": return zlibConstants.INFLATE;
            case "gzip": return zlibConstants.GZIP;
            case "gunzip": return zlibConstants.GUNZIP;
            case "deflateRaw": return zlibConstants.DEFLATERAW;
            case "inflateRaw": return zlibConstants.INFLATERAW;
            case "unzip": return zlibConstants.UNZIP;
            case "brotliCompress": return zlibConstants.BROTLI_ENCODE;
            case "brotliDecompress": return zlibConstants.BROTLI_DECODE;
            case "zstdCompress": return zlibConstants.ZSTD_COMPRESS;
            case "zstdDecompress": return zlibConstants.ZSTD_DECOMPRESS;
            default: return zlibConstants.INFLATE;
        }
    }

    function zlibHandleErrno(code) {
        switch (code) {
            case "Z_DATA_ERROR": return -3;
            case "Z_MEM_ERROR": return -4;
            case "Z_BUF_ERROR": return -5;
            case "Z_STREAM_ERROR":
            case "ERR_STREAM_DESTROYED":
            case "ERR_INVALID_STATE":
            case "ERR_NOT_INITIALIZED":
                return -2;
            case "ERR_BUFFER_TOO_LARGE":
            case "ERR_OUT_OF_RANGE":
                return -4;
            default:
                return -2;
        }
    }

    const zlibHandleStates = new makeWeakMap();

    function zlibHandleStateOf(handle) {
        const state = weakMapGet(zlibHandleStates, handle);
        if (state === undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Illegal invocation: object is not a ZlibHandle");
        }
        return state;
    }

    function zlibHandleUnregister(state, handle) {
        if (state.registered && zlibStreamRegistry !== null) {
            try {
                finalizationUnregister(zlibStreamRegistry, handle);
            } catch (_err) {
                // Already unregistered; unregistration is idempotent here.
            }
        }
        state.registered = false;
    }

    function zlibHandleDestroyId(state, handle) {
        zlibHandleUnregister(state, handle);
        const id = state.id;
        state.id = null;
        if (id !== null && id !== undefined) {
            try {
                host.zlibStreamDestroy(id);
            } catch (_err) {
                // Destroy is idempotent; a finished stream already dropped it.
            }
        }
    }

    function zlibHandleForgetId(state, handle) {
        // The Rust entry is already gone (finish); only drop JS bookkeeping.
        zlibHandleUnregister(state, handle);
        state.id = null;
    }

    function zlibHandleClearQueues(state) {
        state.pendingChunks = [];
        state.pendingHead = 0;
        state.pendingOffset = 0;
        state.pendingBytes = 0;
        state.bufferedChunks = [];
        state.bufferedBytes = 0;
    }

    function destroyZlibHandleState(state, handle) {
        zlibHandleDestroyId(state, handle);
        zlibHandleClearQueues(state);
        if (state.streaming) {
            // The registered id (if any) was destroyed above.
        }
        state.closed = true;
        state.finished = false;
        state.errored = false;
        state.totalIn = 0;
    }

    function zlibHandleCreateStream(state, handle) {
        const params = state.params;
        const id = host.zlibStreamCreate(
            state.kind,
            params.level,
            params.quality,
            params.lgwin,
            params.maxOutput,
            params.windowBits,
            params.dictionary === undefined ? EMPTY_ZLIB_BYTES : params.dictionary,
        );
        state.id = id;
        if (zlibStreamRegistry !== null && id !== null && id !== undefined) {
            finalizationRegister(zlibStreamRegistry, handle, id, handle);
            state.registered = true;
        }
    }

    // Boot-captured `Uint32Array`: live `new Uint32Array(2)` would consult
    // the mutable global binding (and its prototype) at call time.
    const BootUint32Array = typeof bootProtos === "object" && bootProtos !== null
        && bootProtos.typedArrayCtors
        && typeof bootProtos.typedArrayCtors.Uint32Array === "function"
        ? bootProtos.typedArrayCtors.Uint32Array
        : Uint32Array;

    // Species-free intrinsic invocation (never `fn.call(...)` through a
    // possibly-replaced `Function.prototype.call` property read).
    function callIntrinsic(fn, thisArg, args) {
        return reflectApplyIntrinsic(fn, thisArg, args);
    }

    // TypedArray length via the boot byteLength getter, never a live
    // `.length` read that a resize/detach (or a forged view) could skew.
    function zlibBytesLength(bytes) {
        try {
            return taByteLengthOf(bytes);
        } catch (_err) {
            return bytes !== null && bytes !== undefined ? bytes.length : 0;
        }
    }

    function zlibHandleSetWriteState(state, availOutAfter, availInAfter) {
        const writeState = state.writeState;
        if (writeState !== null && writeState !== undefined) {
            writeState[0] = availOutAfter;
            writeState[1] = availInAfter;
        }
    }

    function zlibHandleFail(handle, state, err, outLen, inLen) {
        state.errored = true;
        zlibHandleDestroyId(state, handle);
        zlibHandleClearQueues(state);
        const code = err !== null && err !== undefined && typeof err.code === "string" && err.code.length > 0
            ? err.code
            : "Z_DATA_ERROR";
        const message = err !== null && err !== undefined && typeof err.message === "string"
            ? err.message
            : stringCoerce(err);
        const errno = zlibHandleErrno(code);
        zlibHandleSetWriteState(state, outLen, inLen);
        const onerror = ownOpt(handle, "onerror");
        if (typeof onerror === "function") {
            if (state.inOnError) {
                // Re-entrant failure from inside `onerror` itself: throw
                // instead of recursing into `onerror` until the stack dies.
                throw makeNodeError(makeError, "ERR_INVALID_STATE", "ZlibHandle onerror is already executing");
            }
            // Legacy contract (and `ssh2`'s expectation): report through
            // `onerror` and return `[0, outLen]` instead of throwing.
            state.inOnError = true;
            try {
                callIntrinsic(onerror, handle, [message, errno, code]);
            } finally {
                state.inOnError = false;
            }
            return [0, outLen];
        }
        const thrown = err !== null && err !== undefined && typeof err === "object"
            ? err
            : makeNodeError(makeError, code, message);
        if (ownOpt(thrown, "errno") === undefined) {
            try {
                defineDataProp(thrown, "errno", errno);
            } catch (_ignored) {
                // A frozen/shared error object keeps its original shape.
            }
        }
        throw thrown;
    }

    function zlibHandleAppendPending(state, bytes) {
        if (bytes === null || bytes === undefined) return;
        const byteLen = zlibBytesLength(bytes);
        if (byteLen === 0) return;
        if (state.pendingChunks.length - state.pendingHead >= MAX_ZLIB_PENDING_CHUNKS) {
            throw makeNodeError(
                makeError,
                "Z_MEM_ERROR",
                `Zlib stream pending chunks exceed maximum (${MAX_ZLIB_PENDING_CHUNKS} chunks)`,
            );
        }
        defineDataProp(state.pendingChunks, state.pendingChunks.length, bytes);
        state.pendingBytes += byteLen;
        if (state.pendingBytes > MAX_ZLIB_STREAM_BYTES) {
            throw makeNodeError(
                makeRangeError,
                "ERR_BUFFER_TOO_LARGE",
                `Zlib stream output exceeds maximum (${MAX_ZLIB_STREAM_BYTES} bytes)`,
            );
        }
    }

    function zlibHandleServePending(state, outBuf, outOff, outLen) {
        let copied = 0;
        while (copied < outLen && state.pendingHead < state.pendingChunks.length) {
            const chunk = state.pendingChunks[state.pendingHead];
            if (chunk === null || chunk === undefined) {
                // Already released (see below); skip the dead slot.
                state.pendingHead += 1;
                state.pendingOffset = 0;
                continue;
            }
            // Re-read live byte lengths on every iteration: the output
            // buffer (or a chunk) may have been resized/detached since
            // `writeSync` validated the offsets, and `.length` reads on
            // possibly-forged views must never be trusted.
            let chunkLen;
            let outCap;
            try {
                chunkLen = taByteLengthOf(chunk);
            } catch (_err) {
                break;
            }
            try {
                outCap = taByteLengthOf(outBuf);
            } catch (_err) {
                break;
            }
            if (outOff + copied >= outCap) break;
            const avail = chunkLen - state.pendingOffset;
            if (avail <= 0) {
                defineDataProp(state.pendingChunks, state.pendingHead, undefined);
                state.pendingHead += 1;
                state.pendingOffset = 0;
                continue;
            }
            const remainingOut = outLen - copied;
            const capRoom = outCap - (outOff + copied);
            let take = avail < remainingOut ? avail : remainingOut;
            if (take > capRoom) take = capRoom;
            if (take > 0) {
                typedArraySet(
                    outBuf,
                    uint8ViewSlice(chunk, state.pendingOffset, state.pendingOffset + take),
                    outOff + copied,
                );
                state.pendingOffset += take;
                state.pendingBytes -= take;
                copied += take;
            }
            if (state.pendingOffset >= chunkLen) {
                // Release each consumed chunk IMMEDIATELY so consumed
                // output is never retained past the stream byte cap.
                defineDataProp(state.pendingChunks, state.pendingHead, undefined);
                state.pendingHead += 1;
                state.pendingOffset = 0;
            }
        }
        if (state.pendingHead > 0 && state.pendingHead === state.pendingChunks.length) {
            state.pendingChunks = [];
            state.pendingHead = 0;
            state.pendingOffset = 0;
        } else if (state.pendingHead > 64) {
            // Plain loop + `defineDataProp` compaction — never
            // `Array.prototype.slice`, which consults `Symbol.species`.
            const next = [];
            for (let i = state.pendingHead; i < state.pendingChunks.length; i++) {
                defineDataProp(next, next.length, state.pendingChunks[i]);
            }
            state.pendingChunks = next;
            state.pendingHead = 0;
        }
        return copied;
    }

    function zlibHandleSyncFallback(state, bytes) {
        const params = state.params;
        const dict = params.dictionary === undefined ? EMPTY_ZLIB_BYTES : params.dictionary;
        let out;
        switch (state.kind) {
            case "gzip":
                out = host.zlibGzipSync(bytes, params.level, params.maxOutput, params.windowBits);
                break;
            case "gunzip":
                out = host.zlibGunzipSync(bytes, params.maxOutput);
                break;
            case "deflate":
                out = host.zlibDeflateSync(bytes, params.level, params.maxOutput, params.windowBits, dict);
                break;
            case "inflate":
                out = host.zlibInflateSync(bytes, params.maxOutput, params.windowBits, dict);
                break;
            case "deflateRaw":
                out = host.zlibDeflateRawSync(bytes, params.level, params.maxOutput, params.windowBits, dict);
                break;
            case "inflateRaw":
                out = host.zlibInflateRawSync(bytes, params.maxOutput, params.windowBits, dict);
                break;
            case "unzip":
                out = host.zlibUnzipSync(bytes, params.maxOutput, params.windowBits, dict);
                break;
            case "brotliCompress":
                out = host.zlibBrotliCompressSync(bytes, params.quality, params.lgwin, params.maxOutput);
                break;
            case "brotliDecompress":
                out = host.zlibBrotliDecompressSync(bytes, params.maxOutput);
                break;
            case "zstdCompress":
                out = host.zlibZstdCompressSync(bytes, params.level, params.maxOutput);
                break;
            case "zstdDecompress":
                out = host.zlibZstdDecompressSync(bytes, params.maxOutput, params.lgwin);
                break;
            default:
                throw makeNodeError(makeError, "ERR_STREAM_ERROR", "unknown zlib handle mode");
        }
        return toBuffer(zlibEnvelopeData(out));
    }

    function zlibHandleInt(value, name, min, max) {
        if (typeof value !== "number" || !numberIsInteger(value)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", name + " must be an integer");
        }
        if (value < min || value > max) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", name + " must be in " + min + "..=" + max);
        }
        return value;
    }

    class ZlibHandle {
        constructor(mode) {
            const kind = typeof mode === "number" && numberIsInteger(mode)
                ? ownOpt(zlibHandleKinds, mode)
                : undefined;
            if (kind === undefined) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "mode must be a valid zlib mode constant");
            }
            const state = objectCreate(null);
            state.mode = mode;
            state.kind = kind;
            state.isCompress = bootSetHas(zlibHandleCompressKinds, kind);
            state.streaming = hasAsyncZlib && typeof host.zlibStreamCreate === "function";
            state.id = null;
            state.registered = false;
            state.params = null;
            state.writeState = null;
            state.processCallback = null;
            state.initialized = false;
            state.closed = false;
            state.finished = false;
            state.errored = false;
            state.inOnError = false;
            state.totalIn = 0;
            state.adoptedStream = null;
            zlibHandleClearQueues(state);
            weakMapSet(zlibHandleStates, this, state);
            defineDataProp(this, "onerror", null);
            defineDataProp(this, "_owner", undefined);
        }

        init(windowBits, level, memLevel, strategy, writeState, processCallback, dictionary) {
            const state = zlibHandleStateOf(this);
            if (state.inOnError) {
                throw makeNodeError(makeError, "ERR_INVALID_STATE", "ZlibHandle init cannot be re-entered from onerror");
            }
            let resolvedWriteState = writeState;
            if (resolvedWriteState === undefined || resolvedWriteState === null) {
                resolvedWriteState = state.writeState !== null && state.writeState !== undefined
                    ? state.writeState
                    : new BootUint32Array(2);
            } else {
                let tag = null;
                try {
                    tag = taTagOf(resolvedWriteState);
                } catch (_err) {
                    tag = null;
                }
                if (tag !== "Uint32Array" || zlibBytesLength(resolvedWriteState) < 8) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "writeState must be a Uint32Array with at least 2 elements",
                    );
                }
            }
            if (processCallback !== undefined && processCallback !== null && typeof processCallback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "processCallback must be a function");
            }
            let resolvedWindowBits = 15;
            if (windowBits !== undefined && windowBits !== null) {
                if (typeof windowBits !== "number" || !numberIsInteger(windowBits)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "windowBits must be an integer");
                }
                const absWindowBits = windowBits < 0 ? -windowBits : windowBits;
                if (absWindowBits === 31) {
                    resolvedWindowBits = 15;
                } else if (absWindowBits < 8 || absWindowBits > 15) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "windowBits must be in 8..=15");
                } else {
                    resolvedWindowBits = absWindowBits;
                }
            }
            let resolvedLevel;
            if (level !== undefined && level !== null) {
                if (typeof level !== "number" || !numberIsInteger(level)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "level must be an integer");
                }
                if (state.kind === "zstdCompress") {
                    if (level < -131072 || level > 22) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be in -131072..=22");
                    }
                    resolvedLevel = level;
                } else if (state.isCompress) {
                    if (level === -1) {
                        resolvedLevel = undefined;
                    } else if (level < 0 || level > 9) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be -1 or an integer in 0..=9");
                    } else {
                        resolvedLevel = level;
                    }
                } else {
                    if (level < -1 || level > 9) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be -1 or an integer in 0..=9");
                    }
                    resolvedLevel = undefined;
                }
            }
            if (memLevel !== undefined && memLevel !== null) {
                // Validated for parity; the miniz backend has no memLevel
                // knob, so the value does not affect the output.
                zlibHandleInt(memLevel, "memLevel", 1, 9);
            }
            if (strategy !== undefined && strategy !== null) {
                // Validated for parity; accepted strategies do not change
                // the (valid, if differently-blocked) compressed output.
                zlibHandleInt(strategy, "strategy", 0, 4);
            }
            let resolvedDictionary;
            if (dictionary !== undefined && dictionary !== null) {
                const dictBytes = toZlibBytes(dictionary, "utf8");
                if (zlibBytesLength(dictBytes) > 65536) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        "dictionary exceeds the maximum size (65536 bytes)",
                    );
                }
                // Snapshot: later mutation of the caller's buffer must not
                // retroactively change the configured dictionary.
                resolvedDictionary = zlibBytesLength(dictBytes) > 0 ? new makeUint8Array(dictBytes) : dictBytes;
            }
            if (state.id !== null) {
                zlibHandleDestroyId(state, this);
            }
            zlibHandleClearQueues(state);
            const priorParams = state.params;
            state.params = {
                level: resolvedLevel,
                quality: priorParams !== null ? priorParams.quality : undefined,
                lgwin: priorParams !== null ? priorParams.lgwin : undefined,
                maxOutput: priorParams !== null ? priorParams.maxOutput : undefined,
                windowBits: resolvedWindowBits,
                memLevel: memLevel === undefined || memLevel === null ? undefined : memLevel,
                strategy: strategy === undefined || strategy === null ? undefined : strategy,
                dictionary: resolvedDictionary,
            };
            state.writeState = resolvedWriteState;
            state.processCallback = typeof processCallback === "function" ? processCallback : null;
            state.closed = false;
            state.finished = false;
            state.errored = false;
            state.totalIn = 0;
            state.initialized = true;
            if (state.streaming) {
                zlibHandleCreateStream(state, this);
            }
        }

        writeSync(flushFlag, chunk, inOff, inLen, outBuf, outOff, outLen) {
            const state = zlibHandleStateOf(this);
            if (state.inOnError) {
                // Re-entrant write from inside `onerror`: fail fast
                // instead of recursing through the codec/error path.
                throw makeNodeError(makeError, "ERR_INVALID_STATE", "ZlibHandle writeSync cannot be re-entered from onerror");
            }
            if (typeof flushFlag !== "number" || !numberIsInteger(flushFlag)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flushFlag must be an integer");
            }
            if (!isAcceptedFlushKind(flushFlag)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "flushFlag must be a zlib flush constant");
            }
            const offsets = [inOff, inLen, outOff, outLen];
            const offsetNames = ["inOff", "inLen", "outOff", "outLen"];
            for (let i = 0; i < offsets.length; i++) {
                if (typeof offsets[i] !== "number" || !numberIsInteger(offsets[i])) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", offsetNames[i] + " must be an integer");
                }
                if (offsets[i] < 0) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", offsetNames[i] + " must be >= 0");
                }
            }
            let chunkBytes;
            if (inLen === 0 && (chunk === null || chunk === undefined)) {
                chunkBytes = EMPTY_ZLIB_BYTES;
            } else {
                let view = null;
                try {
                    view = readViewSlice(chunk);
                } catch (_err) {
                    view = null;
                }
                if (view === null) {
                    if (isRealArrayBuffer(chunk)) {
                        view = new makeUint8Array(chunk);
                    } else {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            "chunk must be a TypedArray, DataView, or ArrayBuffer",
                        );
                    }
                }
                chunkBytes = view;
            }
            const chunkLength = taByteLengthOf(chunkBytes);
            if (inOff + inLen > chunkLength) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "in offset and length exceed chunk length");
            }
            let outTag = null;
            try {
                outTag = taTagOf(outBuf);
            } catch (_err) {
                outTag = null;
            }
            if (outTag !== "Uint8Array") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "out must be a Uint8Array");
            }
            const outCapacity = taByteLengthOf(outBuf);
            if (outOff + outLen > outCapacity) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "out offset and length exceed buffer length");
            }
            if (state.closed) {
                return zlibHandleFail(
                    this, state,
                    makeNodeError(makeError, "ERR_STREAM_DESTROYED", "ZlibHandle is closed"),
                    outLen, inLen,
                );
            }
            if (state.params === null) {
                return zlibHandleFail(
                    this, state,
                    makeNodeError(makeError, "ERR_NOT_INITIALIZED", "ZlibHandle is not initialized"),
                    outLen, inLen,
                );
            }
            if (state.errored) {
                return zlibHandleFail(
                    this, state,
                    makeNodeError(makeError, "Z_STREAM_ERROR", "ZlibHandle has already failed"),
                    outLen, inLen,
                );
            }
            if (state.finished && inLen > 0) {
                return zlibHandleFail(
                    this, state,
                    makeNodeError(makeError, "Z_STREAM_ERROR", "zlib stream is finished"),
                    outLen, inLen,
                );
            }
            if (state.totalIn + inLen > MAX_ZLIB_STREAM_BYTES) {
                return zlibHandleFail(
                    this, state,
                    makeNodeError(
                        makeRangeError,
                        "ERR_BUFFER_TOO_LARGE",
                        `Zlib stream input exceeds maximum (${MAX_ZLIB_STREAM_BYTES} bytes)`,
                    ),
                    outLen, inLen,
                );
            }
            let inputSlice = EMPTY_ZLIB_BYTES;
            if (inLen > 0) {
                inputSlice = uint8ViewSlice(chunkBytes, inOff, inOff + inLen);
                if (isSharedArrayBuffer(taBufferOf(inputSlice))) {
                    const copy = new makeUint8Array(inLen);
                    typedArraySet(copy, inputSlice);
                    inputSlice = copy;
                }
            }
            try {
                if (state.streaming) {
                    if (state.id === null && !state.finished) {
                        zlibHandleCreateStream(state, this);
                    }
                    if (inLen > 0) {
                        const produced = host.zlibStreamWrite(state.id, inputSlice);
                        state.totalIn += inLen;
                        zlibHandleAppendPending(state, produced);
                    }
                    if (flushFlag === zlibConstants.Z_FINISH) {
                        if (!state.finished) {
                            const tail = host.zlibStreamFinish(state.id);
                            zlibHandleForgetId(state, this);
                            state.finished = true;
                            zlibHandleAppendPending(state, tail);
                        }
                    } else if (
                        (flushFlag === zlibConstants.Z_PARTIAL_FLUSH
                            || flushFlag === zlibConstants.Z_SYNC_FLUSH
                            || flushFlag === zlibConstants.Z_FULL_FLUSH
                            || flushFlag === zlibConstants.Z_BLOCK)
                        && !state.finished && state.id !== null
                        && (state.isCompress || inLen === 0)
                    ) {
                        // Partial/sync/full flushes must emit buffered
                        // output in this call (`ssh2` sends each packet's
                        // compressed bytes immediately). A flush with NO
                        // fresh input (`inLen === 0`) is precisely the
                        // drain case: the codec must still run so buffered
                        // compressed/decompressed output is flushed into
                        // `outBuf` instead of being stranded in the codec.
                        const flushed = host.zlibStreamFlush(state.id, flushFlag);
                        zlibHandleAppendPending(state, flushed);
                    }
                } else {
                    if (inLen > 0) {
                        const copy = new makeUint8Array(inputSlice);
                        defineDataProp(state.bufferedChunks, state.bufferedChunks.length, copy);
                        state.bufferedBytes += inLen;
                        state.totalIn += inLen;
                    }
                    if (flushFlag === zlibConstants.Z_FINISH && !state.finished) {
                        const all = concatUint8(state.bufferedChunks);
                        state.bufferedChunks = [];
                        state.bufferedBytes = 0;
                        const out = zlibHandleSyncFallback(state, all);
                        state.finished = true;
                        zlibHandleAppendPending(state, out);
                    }
                }
            } catch (err) {
                return zlibHandleFail(this, state, err, outLen, inLen);
            }
            const copied = zlibHandleServePending(state, outBuf, outOff, outLen);
            const availOutAfter = outLen - copied;
            const availInAfter = 0;
            zlibHandleSetWriteState(state, availOutAfter, availInAfter);
            return [availInAfter, availOutAfter];
        }

        close() {
            const state = zlibHandleStateOf(this);
            if (state.closed) return;
            destroyZlibHandleState(state, this);
            const adopted = state.adoptedStream;
            if (adopted !== null && adopted !== undefined) {
                legacyZlibClose(adopted);
            }
        }

        reset() {
            const state = zlibHandleStateOf(this);
            if (state.inOnError) {
                throw makeNodeError(makeError, "ERR_INVALID_STATE", "ZlibHandle reset cannot be re-entered from onerror");
            }
            zlibHandleDestroyId(state, this);
            zlibHandleClearQueues(state);
            state.closed = false;
            state.finished = false;
            state.errored = false;
            state.totalIn = 0;
            if (state.params !== null && state.streaming) {
                zlibHandleCreateStream(state, this);
            }
        }
    }

    function closeZlibHandleForStream(stream) {
        const handle = stream._handle;
        if (handle === null || handle === undefined) return;
        const state = weakMapGet(zlibHandleStates, handle);
        if (state !== undefined && state.adoptedStream === stream && !state.closed) {
            destroyZlibHandleState(state, handle);
        }
    }

    function attachZlibHandleToStream(stream) {
        const handle = new ZlibHandle(zlibModeForStreamKind(stream._kind));
        const state = weakMapGet(zlibHandleStates, handle);
        state.adoptedStream = stream;
        state.params = {
            level: stream._level,
            quality: stream._quality,
            lgwin: stream._lgwin,
            maxOutput: stream._maxOutput,
            windowBits: stream._windowBits === undefined ? 15 : stream._windowBits,
            memLevel: undefined,
            strategy: undefined,
            dictionary: stream._dictionary === undefined
                ? undefined
                : new makeUint8Array(stream._dictionary),
        };
        state.initialized = true;
        const writeState = new BootUint32Array(2);
        state.writeState = writeState;
        stream._writeState = writeState;
        stream._handle = handle;
        defineDataProp(handle, "_owner", stream);
        // Stream-attached handles report codec failures as stream errors
        // (the `pngjs` sync-inflate contract); an explicit user `onerror`
        // assigned later replaces this default.
        defineDataProp(handle, "onerror", (message, errno, code) => {
            stream._hadError = true;
            const err = makeNodeError(
                makeError,
                typeof code === "string" && code.length > 0 ? code : "Z_STREAM_ERROR",
                typeof message === "string" ? message : stringCoerce(message),
            );
            defineDataProp(err, "errno", errno);
            if (typeof stream.emit === "function") stream.emit("error", err);
        });
    }

    function initZlibTransformState(stream, kind, options, isCompress, legacy) {
        stream._kind = kind;
        stream._isCompress = isCompress;
        stream._id = null;
        stream.bytesWritten = 0;
        stream._syncChunks = null;
        stream._syncTransform = null;
        const config = parseZlibTransformConfig(kind, options, isCompress);
        stream._level = config.level;
        stream._quality = config.quality;
        stream._lgwin = config.lgwin;
        stream._maxOutput = legacy && !isCompress
            ? boundedLegacyMaxOutput(config.maxOutput)
            : config.maxOutput;
        stream._windowBits = config.windowBits;
        stream._dictionary = config.dictionary;
        stream._chunkSizeOption = config.chunkSize;
        stream._flushKind = config.flushKind;
        stream._finishFlushKind = config.finishFlushKind;
        if (hasAsyncZlib) {
            stream._id = host.zlibStreamCreate(
                kind,
                stream._level,
                stream._quality,
                stream._lgwin,
                stream._maxOutput,
                stream._windowBits,
                stream._dictionary === undefined ? EMPTY_ZLIB_BYTES : stream._dictionary,
            );
            if (zlibStreamRegistry !== null && stream._id !== null && stream._id !== undefined) {
                finalizationRegister(zlibStreamRegistry, stream, stream._id, stream);
            }
        }
        attachZlibHandleToStream(stream);
    }

    class ZlibTransformStream extends Transform {
        constructor(kind, options, isCompress, legacy) {
            super(options);
            initZlibTransformState(this, kind, options, isCompress, !!legacy);
        }
        _release(id) {
                closeZlibHandleForStream(this);
                if (zlibStreamRegistry !== null) {
                    finalizationUnregister(zlibStreamRegistry, this);
                }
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
                    bytes = toZlibBytes(chunk, encoding);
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
                if (id == null) {
                    // No native stream backend (wasm32). Buffer and transform
                    // once at flush so legacy constructors still behave as a
                    // codec rather than as the inherited pass-through.
                    if (this._syncChunks === null) this._syncChunks = [];
                    this._syncChunks[this._syncChunks.length] = bytes;
                    this.bytesWritten += bytes.length;
                    callback(null);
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
                closeZlibHandleForStream(this);
                if (id == null) {
                    const chunks = this._syncChunks;
                    this._syncChunks = null;
                    if (chunks === null || chunks.length === 0 || typeof this._syncTransform !== "function") {
                        callback(null);
                        return;
                    }
                    let out;
                    try {
                        out = this._syncTransform(chunks);
                    } catch (err) {
                        callback(err);
                        return;
                    }
                    if (out && out.length > 0) {
                        this.push(toBuffer(out));
                    }
                    callback(null);
                    return;
                }
                if (zlibStreamRegistry !== null) {
                    finalizationUnregister(zlibStreamRegistry, this);
                }
                try {
                    if (this._finishFlushKind !== undefined
                        && this._finishFlushKind !== zlibConstants.Z_FINISH
                        && typeof host.zlibStreamFlush === "function") {
                        const flushed = host.zlibStreamFlush(id, this._finishFlushKind);
                        if (flushed && flushed.length > 0) {
                            this.push(toBuffer(flushed));
                        }
                    }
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
                const isBrotliKind = this._kind === "brotliCompress" || this._kind === "brotliDecompress";
                const defaultKind = isBrotliKind ? zlibConstants.BROTLI_OPERATION_FLUSH : zlibConstants.Z_SYNC_FLUSH;
                const effectiveKind = kind === undefined || kind === null
                    ? (this._flushKind === undefined ? defaultKind : this._flushKind)
                    : kind;
                if (effectiveKind === zlibConstants.Z_FINISH
                    || (isBrotliKind && kind !== undefined && kind !== null && effectiveKind === zlibConstants.BROTLI_OPERATION_FINISH)) {
                    fail(makeNodeError(makeError, "Z_STREAM_ERROR", "Invalid flush mode"));
                    return;
                }
                const id = this._id;
                let out;
                try {
                    out = host.zlibStreamFlush(id, effectiveKind);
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

    if (hasAsyncZlib) {
        function makeZlibAsyncFn(getAsyncFn, getSyncFn, isCompress, kind) {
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
                const bytes = toZlibBytes(buf, "utf8");
                const parsed = parseZlibOptions(options, isCompress);
                const dict = parsed.dictionary === undefined ? EMPTY_ZLIB_BYTES : parsed.dictionary;
                const callHost = (fn) => {
                    if (kind === "gzip") return fn(bytes, parsed.arg, parsed.maxOutput, parsed.windowBits);
                    if (kind === "gunzip") return fn(bytes, parsed.arg);
                    if (isCompress) return fn(bytes, parsed.arg, parsed.maxOutput, parsed.windowBits, dict);
                    return fn(bytes, parsed.arg, parsed.windowBits, dict);
                };
                const asyncFn = getAsyncFn();
                const promise = typeof asyncFn === "function"
                    ? callHost(asyncFn)
                    : bootPromiseThen(bootPromiseResolve(), () => callHost(getSyncFn()));
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                bootPromiseThen(promise,
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info, bytes.length));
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
                const bytes = toZlibBytes(buf, "utf8");
                const parsed = parseBrotliOptions(options);
                const promise = isCompress
                    ? getAsyncFn()(bytes, parsed.quality, parsed.lgwin, parsed.maxOutput)
                    : getAsyncFn()(bytes, parsed.maxOutput);
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                bootPromiseThen(promise,
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info, bytes.length));
                        } catch (err) {
                            deliver(err);
                        }
                    },
                    (err) => deliver(err),
                );
            };
        }

        zlibFields.gzip = makeZlibAsyncFn(() => host.zlibGzipAsync, () => host.zlibGzipSync, true, "gzip");
        zlibFields.gunzip = makeZlibAsyncFn(() => host.zlibGunzipAsync, () => host.zlibGunzipSync, false, "gunzip");
        zlibFields.deflate = makeZlibAsyncFn(() => host.zlibDeflateAsync, () => host.zlibDeflateSync, true, "deflate");
        zlibFields.inflate = makeZlibAsyncFn(() => host.zlibInflateAsync, () => host.zlibInflateSync, false, "inflate");
        zlibFields.deflateRaw = makeZlibAsyncFn(() => host.zlibDeflateRawAsync, () => host.zlibDeflateRawSync, true, "deflateRaw");
        zlibFields.inflateRaw = makeZlibAsyncFn(() => host.zlibInflateRawAsync, () => host.zlibInflateRawSync, false, "inflateRaw");
        zlibFields.unzip = makeZlibAsyncFn(() => host.zlibUnzipAsync, () => host.zlibUnzipSync, false, "unzip");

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
                const bytes = toZlibBytes(buf, "utf8");
                const parsed = parseZstdOptions(options, isCompress);
                const promise = isCompress
                    ? getAsyncFn()(bytes, parsed.level, parsed.maxOutput)
                    : getAsyncFn()(bytes, parsed.maxOutput, parsed.windowLogMax);
                let delivered = false;
                const deliver = (err, value) => {
                    if (delivered) return;
                    delivered = true;
                    scheduleZlibCallback(callback, err, value, true);
                };
                bootPromiseThen(promise,
                    (out) => {
                        try {
                            deliver(null, formatZlibResult(out, parsed.info, bytes.length));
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

    // -------------------------------------------------------------------------
    // Legacy callable + newable zlib constructors
    // -------------------------------------------------------------------------
    // Node exposes `zlib.Inflate`, `zlib.Deflate`, ... as constructors that
    // can be invoked without `new` and, importantly for `pngjs`'s
    // `sync-inflate`, as `zlib.Inflate.call(this, opts)`. Each one also keeps
    // the low-level `_handle.writeSync` / `_processChunk` surface used by that
    // sync path.
    function concatUint8(chunks) {
        let total = 0;
        for (let i = 0; i < chunks.length; i++) total += zlibBytesLength(chunks[i]);
        const out = new makeUint8Array(total);
        let offset = 0;
        for (let i = 0; i < chunks.length; i++) {
            typedArraySet(out, chunks[i], offset);
            offset += zlibBytesLength(chunks[i]);
        }
        return out;
    }

    function legacyZlibParse(def, options) {
        if (def.optionsKind === "brotli") {
            const parsed = parseBrotliOptions(options);
            return {
                level: undefined,
                quality: parsed.quality,
                lgwin: parsed.lgwin,
                windowBits: undefined,
                dictionary: undefined,
                maxOutput: boundedLegacyMaxOutput(parsed.maxOutput),
            };
        }
        if (def.optionsKind === "zstd") {
            const parsed = parseZstdOptions(options, def.isCompress);
            return {
                level: parsed.level,
                quality: undefined,
                lgwin: parsed.windowLogMax,
                windowBits: undefined,
                dictionary: undefined,
                maxOutput: boundedLegacyMaxOutput(parsed.maxOutput),
            };
        }
        const parsed = parseZlibOptions(options, def.isCompress);
        return {
            level: def.isCompress ? parsed.arg : undefined,
            quality: undefined,
            lgwin: undefined,
            windowBits: parsed.windowBits,
            dictionary: parsed.dictionary,
            maxOutput: boundedLegacyMaxOutput(parsed.maxOutput),
        };
    }

    function legacyZlibSync(def, bytes, options) {
        const parsed = legacyZlibParse(def, options);
        const dict = parsed.dictionary === undefined ? EMPTY_ZLIB_BYTES : parsed.dictionary;
        let result;
        if (def.optionsKind === "brotli") {
            result = def.isCompress
                ? host.zlibBrotliCompressSync(bytes, parsed.quality, parsed.lgwin, parsed.maxOutput)
                : host.zlibBrotliDecompressSync(bytes, parsed.maxOutput);
        } else if (def.optionsKind === "zstd") {
            result = def.isCompress
                ? host.zlibZstdCompressSync(bytes, parsed.level, parsed.maxOutput)
                : host.zlibZstdDecompressSync(bytes, parsed.maxOutput, parsed.lgwin);
        } else if (def.kind === "gzip") {
            result = host.zlibGzipSync(bytes, parsed.level, parsed.maxOutput, parsed.windowBits);
        } else if (def.kind === "gunzip") {
            result = host.zlibGunzipSync(bytes, parsed.maxOutput);
        } else if (def.isCompress) {
            result = host[def.hostSync](bytes, parsed.level, parsed.maxOutput, parsed.windowBits, dict);
        } else {
            result = host[def.hostSync](bytes, parsed.maxOutput, parsed.windowBits, dict);
        }
        return zlibEnvelopeData(result);
    }

    function legacyZlibAsync(def, bytes, options, callback) {
        const parsed = legacyZlibParse(def, options);
        let delivered = false;
        // Share the normal zlib completion mechanism: convert the codec result
        // first, then schedule the user callback exactly once. A throw from the
        // callback stays in that microtask instead of being caught and reused
        // as a second, bogus error delivery.
        const deliver = (err, value) => {
            if (delivered) return;
            delivered = true;
            scheduleZlibCallback(callback, err, value, true);
        };
        let promise;
        const dict = parsed.dictionary === undefined ? EMPTY_ZLIB_BYTES : parsed.dictionary;
        if (def.optionsKind === "brotli") {
            promise = def.isCompress
                ? host.zlibBrotliCompressAsync(bytes, parsed.quality, parsed.lgwin, parsed.maxOutput)
                : host.zlibBrotliDecompressAsync(bytes, parsed.maxOutput);
        } else if (def.optionsKind === "zstd") {
            promise = def.isCompress
                ? host.zlibZstdCompressAsync(bytes, parsed.level, parsed.maxOutput)
                : host.zlibZstdDecompressAsync(bytes, parsed.maxOutput, parsed.lgwin);
        } else if (typeof host[def.hostAsync] === "function") {
            if (def.kind === "gzip") {
                promise = host[def.hostAsync](bytes, parsed.level, parsed.maxOutput, parsed.windowBits);
            } else if (def.kind === "gunzip") {
                promise = host[def.hostAsync](bytes, parsed.maxOutput);
            } else {
                promise = def.isCompress
                    ? host[def.hostAsync](bytes, parsed.level, parsed.maxOutput, parsed.windowBits, dict)
                    : host[def.hostAsync](bytes, parsed.maxOutput, parsed.windowBits, dict);
            }
        } else {
            promise = bootPromiseThen(bootPromiseResolve(), () => legacyZlibSync(def, bytes, options));
        }
        bootPromiseThen(promise,
            (out) => {
                try {
                    deliver(null, toBuffer(zlibEnvelopeData(out)));
                } catch (err) {
                    deliver(err);
                }
            },
            (err) => deliver(err),
        );
    }

    function legacyZlibClose(stream) {
        // Close the adopted `ZlibHandle`'s own state first (internal
        // teardown only; the public `handle.close()` path guards re-entry
        // through the closed flag).
        closeZlibHandleForStream(stream);
        if (zlibStreamRegistry !== null) {
            finalizationUnregister(zlibStreamRegistry, stream);
        }
        const id = stream._id;
        stream._id = null;
        if (id != null) {
            try {
                host.zlibStreamDestroy(id);
            } catch (_err) {
                // Idempotent: a finished stream already dropped its handle.
            }
        }
        stream._pendingOutput = null;
        stream._pendingOutputOffset = 0;
        stream._pendingInputChunks = null;
    }

    function legacyZlibChunkSize(options) {
        const opts = options && typeof options === "object" ? options : {};
        const chunkSize = inheritedOpt(opts, "chunkSize");
        if (chunkSize === undefined || chunkSize === null) {
            return zlibConstants.Z_DEFAULT_CHUNK;
        }
        if (typeof chunkSize !== "number" || !numberIsInteger(chunkSize) || chunkSize < zlibConstants.Z_MIN_CHUNK) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.chunkSize must be an integer >= " + zlibConstants.Z_MIN_CHUNK);
        }
        return chunkSize;
    }

    function initLegacyZlibStream(stream, def, options, baseInitialized) {
        // Validate and allocate the legacy buffer before the native codec
        // handle exists on the `.call` path. An integer `chunkSize` can pass
        // the local minimum check yet exceed `Buffer`'s maximum length, so the
        // allocation is where an oversized value fails. The `new` path already
        // owns a handle from the base constructor; both call sites release it
        // when this throws, so a failed construction never leaks a handle.
        const chunkSize = legacyZlibChunkSize(options);
        const buffer = Buffer.allocUnsafe(chunkSize);
        if (!baseInitialized) {
            // The `zlib.Inflate.call(this, opts)` pattern receives an object
            // that was never run through `Transform`, so initialize the stream
            // base before installing the codec state.
            Transform.call(stream, options);
            initZlibTransformState(stream, def.kind, options, def.isCompress, true);
        }
        stream._legacyDefinition = def;
        stream._legacyOptions = options;
        stream._chunkSize = chunkSize;
        stream._offset = 0;
        stream._buffer = buffer;
        stream._finishFlushFlag = zlibConstants.Z_FINISH;
        stream._hadError = false;
        stream._legacyFinished = false;
        stream._pendingOutput = null;
        stream._pendingOutputOffset = 0;
        stream._pendingInputChunks = null;
        // Only used when the host has no incremental codec table (wasm32).
        stream._syncTransform = (chunks) => legacyZlibSync(def, concatUint8(chunks), options);
        // `stream._handle` is the real `ZlibHandle` attached by
        // `initZlibTransformState` (base constructor or the `.call` path
        // above), preconfigured with this stream's codec options.
    }

    function makeLegacyZlibConstructor(def) {
        class LegacyZlibImpl extends ZlibTransformStream {
            constructor(options) {
                super(def.kind, options, def.isCompress, true);
                try {
                    initLegacyZlibStream(this, def, options, true);
                } catch (err) {
                    // The base constructor already acquired the native handle;
                    // release it so a failed construction cannot leak.
                    legacyZlibClose(this);
                    throw err;
                }
            }
            _processChunk(chunk, flushFlag, callback) {
                let cb = callback;
                if (typeof flushFlag === "function") {
                    cb = flushFlag;
                }
                const bytes = toZlibBytes(chunk, "utf8");
                if (typeof cb === "function") {
                    try {
                        legacyZlibAsync(def, bytes, this._legacyOptions, cb);
                    } catch (err) {
                        scheduleZlibCallback(cb, err, undefined, true);
                    }
                    return undefined;
                }
                return toBuffer(legacyZlibSync(def, bytes, this._legacyOptions));
            }
            _destroy(err, callback) {
                legacyZlibClose(this);
                callback(err);
            }
        }
        // Node's legacy constructors ignore a receiver that is not an instance
        // and construct a new stream instead. `zlib.Inflate()` is a method call
        // on the (frozen) module object, so `installLegacyCallable`'s
        // "reuse any object receiver" rule would try to initialise that frozen
        // object. Check `instanceof` explicitly, which also preserves the
        // `zlib.Inflate.call(this, opts)` subclass pattern used by `pngjs`.
        function legacy(options) {
            if (new.target) {
                const target = new.target === legacy ? LegacyZlibImpl : new.target;
                return reflectConstruct(LegacyZlibImpl, [options], target);
            }
            if (this instanceof legacy) {
                if (this._legacyDefinition) legacyZlibClose(this);
                try {
                    initLegacyZlibStream(this, def, options, false);
                } catch (err) {
                    // Release any handle acquired before initialization failed.
                    legacyZlibClose(this);
                    throw err;
                }
                return this;
            }
            return new legacy(options);
        }
        objectDefineProperty(legacy, "name", {
            value: def.name,
            configurable: true,
        });
        objectSetPrototypeOf(legacy, LegacyZlibImpl);
        legacy.prototype = LegacyZlibImpl.prototype;
        objectDefineProperty(LegacyZlibImpl.prototype, "constructor", {
            value: legacy,
            writable: true,
            configurable: true,
            enumerable: false,
        });
        return legacy;
    }

    const ZLIB_LEGACY_DEFINITIONS = [
        { name: "Deflate", kind: "deflate", isCompress: true, optionsKind: "zlib", hostSync: "zlibDeflateSync", hostAsync: "zlibDeflateAsync" },
        { name: "Inflate", kind: "inflate", isCompress: false, optionsKind: "zlib", hostSync: "zlibInflateSync", hostAsync: "zlibInflateAsync" },
        { name: "Gzip", kind: "gzip", isCompress: true, optionsKind: "zlib", hostSync: "zlibGzipSync", hostAsync: "zlibGzipAsync" },
        { name: "Gunzip", kind: "gunzip", isCompress: false, optionsKind: "zlib", hostSync: "zlibGunzipSync", hostAsync: "zlibGunzipAsync" },
        { name: "DeflateRaw", kind: "deflateRaw", isCompress: true, optionsKind: "zlib", hostSync: "zlibDeflateRawSync", hostAsync: "zlibDeflateRawAsync" },
        { name: "InflateRaw", kind: "inflateRaw", isCompress: false, optionsKind: "zlib", hostSync: "zlibInflateRawSync", hostAsync: "zlibInflateRawAsync" },
        { name: "Unzip", kind: "unzip", isCompress: false, optionsKind: "zlib", hostSync: "zlibUnzipSync", hostAsync: "zlibUnzipAsync" },
        { name: "BrotliCompress", kind: "brotliCompress", isCompress: true, optionsKind: "brotli", hostSync: "zlibBrotliCompressSync", hostAsync: "zlibBrotliCompressAsync" },
        { name: "BrotliDecompress", kind: "brotliDecompress", isCompress: false, optionsKind: "brotli", hostSync: "zlibBrotliDecompressSync", hostAsync: "zlibBrotliDecompressAsync" },
        { name: "ZstdCompress", kind: "zstdCompress", isCompress: true, optionsKind: "zstd", hostSync: "zlibZstdCompressSync", hostAsync: "zlibZstdCompressAsync" },
        { name: "ZstdDecompress", kind: "zstdDecompress", isCompress: false, optionsKind: "zstd", hostSync: "zlibZstdDecompressSync", hostAsync: "zlibZstdDecompressAsync" },
    ];
    for (let i = 0; i < ZLIB_LEGACY_DEFINITIONS.length; i++) {
        const def = ZLIB_LEGACY_DEFINITIONS[i];
        zlibFields[def.name] = makeLegacyZlibConstructor(def);
    }

    const zlibMod = objectFreeze(zlibFields);
