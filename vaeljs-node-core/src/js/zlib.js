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
    });

    function parseZlibOptions(options, isCompress) {
        if (options === undefined || options === null) {
            return { arg: undefined, info: false };
        }
        if (typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const info = Boolean(ownOpt(options, "info"));
        if (isCompress) {
            const level = ownOpt(options, "level");
            if (level === undefined || level === null || level === -1) {
                return { arg: undefined, info };
            }
            if (typeof level !== "number" || !numberIsInteger(level) || level < 0 || level > 9) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "level must be -1 or an integer in 0..=9");
            }
            return { arg: level, info };
        }
        const maxOut = ownOpt(options, "maxOutputLength");
        if (maxOut === undefined || maxOut === null) {
            return { arg: undefined, info };
        }
        if (typeof maxOut !== "number" || !numberIsInteger(maxOut) || maxOut < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxOutputLength must be a non-negative integer");
        }
        return { arg: maxOut, info };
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
        crc32: crc32Fn,
        constants: zlibConstants,
        codes: zlibCodes,
    };

    if (hasAsyncZlib) {
        const MAX_ZLIB_STREAM_BYTES = 64 * 1024 * 1024;

        class ZlibTransformStream extends Transform {
            constructor(opAsync, opSync, options, isCompress) {
                super(options);
                this._opAsync = opAsync;
                this._opSync = opSync;
                this._parsed = parseZlibOptions(options, isCompress);
                this._chunks = [];
                this.bytesWritten = 0;
            }
            _transform(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding);
                if (this.bytesWritten + bytes.length > MAX_ZLIB_STREAM_BYTES) {
                    callback(makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        `Zlib stream buffered input exceeds maximum (${MAX_ZLIB_STREAM_BYTES} bytes)`,
                    ));
                    return;
                }
                this._chunks.push(bytes);
                this.bytesWritten += bytes.length;
                callback(null);
            }
            _flush(callback) {
                const combined = new makeUint8Array(this.bytesWritten);
                let offset = 0;
                for (let i = 0; i < this._chunks.length; i++) {
                    typedArraySet(combined, this._chunks[i], offset);
                    offset += this._chunks[i].length;
                }
                this._chunks.length = 0;
                this.bytesWritten = 0;
                const arg = this._parsed.arg;
                const promise = typeof this._opAsync === "function"
                    ? this._opAsync(combined, arg)
                    : Promise.resolve().then(() => this._opSync(combined, arg));
                promise.then(
                    (out) => {
                        this.push(toBuffer(out));
                        callback(null);
                    },
                    (err) => callback(err),
                );
            }
            flush(kindOrCb, maybeCb) {
                const cb = typeof kindOrCb === "function" ? kindOrCb : maybeCb;
                if (this._chunks.length > 0) {
                    this._flush((err) => {
                        if (typeof cb === "function") cb(err ?? null);
                        else if (err) this.emit("error", err);
                    });
                } else if (typeof cb === "function") {
                    scheduleMicrotask(() => cb(null));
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
                promise.then(
                    (out) => callback(null, formatZlibResult(out, parsed.info)),
                    (err) => callback(err),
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

        zlibFields.createGzip = (opts) => new ZlibTransformStream(host.zlibGzipAsync, host.zlibGzipSync, opts, true);
        zlibFields.createGunzip = (opts) => new ZlibTransformStream(host.zlibGunzipAsync, host.zlibGunzipSync, opts, false);
        zlibFields.createDeflate = (opts) => new ZlibTransformStream(host.zlibDeflateAsync, host.zlibDeflateSync, opts, true);
        zlibFields.createInflate = (opts) => new ZlibTransformStream(host.zlibInflateAsync, host.zlibInflateSync, opts, false);
        zlibFields.createDeflateRaw = (opts) => new ZlibTransformStream(host.zlibDeflateRawAsync, host.zlibDeflateRawSync, opts, true);
        zlibFields.createInflateRaw = (opts) => new ZlibTransformStream(host.zlibInflateRawAsync, host.zlibInflateRawSync, opts, false);
        zlibFields.createUnzip = (opts) => new ZlibTransformStream(host.zlibUnzipAsync, host.zlibUnzipSync, opts, false);
    }

    const zlibMod = Object.freeze(zlibFields);
