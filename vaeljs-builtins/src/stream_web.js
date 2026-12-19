    // -------------------------------------------------------------------------
    // node:stream/web
    // -------------------------------------------------------------------------
    const makeStreamPromise = Promise;
    const streamPromiseResolve = Promise.resolve.bind(Promise);
    const streamPromiseReject = Promise.reject.bind(Promise);
    const streamPromiseThen = fnCallBind(Promise.prototype.then);
    const streamPromiseCatch = (promise, onRejected) => streamPromiseThen(promise, undefined, onRejected);
    const streamDefineProperty = Object.defineProperty;
    const streamDeleteProperty = Reflect.deleteProperty;
    // Species-safe noop silencing: a poisoned Promise[Symbol.species] getter
    // must never throw synchronously out of internal getters/releaseLock.
    // Per ECMA-262 7.3.22 SpeciesConstructor, an own `constructor` of
    // `undefined` returns the default %Promise% directly without touching
    // Promise[Symbol.species]; deleting the temporary own property then
    // restores `p.constructor === Promise` via the prototype chain.
    const streamUndefCtorDesc = Object.freeze({
        __proto__: null,
        value: undefined,
        writable: true,
        configurable: true,
        enumerable: false,
    });
    function silenceRejection(p) {
        let patched = false;
        try {
            streamDefineProperty(p, "constructor", streamUndefCtorDesc);
            patched = true;
        } catch { /* ignore */ }
        try {
            streamPromiseCatch(p, () => {});
        } catch { /* ignore */ }
        finally {
            if (patched) {
                try { streamDeleteProperty(p, "constructor"); } catch { /* ignore */ }
            }
        }
    }
    const streamReflectApply = Reflect.apply;
    const streamObjectPrototype = Object.prototype;
    const streamNumberIsNaN = Number.isNaN;
    const streamTextEncoder = typeof TextEncoder === "function" ? TextEncoder : null;
    const streamTextDecoder = typeof TextDecoder === "function" ? TextDecoder : null;
    const streamUint8Array = Uint8Array;
    const streamTextEncoderEncode = streamTextEncoder !== null ? fnCallBind(streamTextEncoder.prototype.encode) : null;
    const streamTextDecoderDecode = streamTextDecoder !== null ? fnCallBind(streamTextDecoder.prototype.decode) : null;
    const streamNumberIsFinite = Number.isFinite;
    const streamNumber = Number;
    const streamDataViewCtor = typeof DataView === "function" ? DataView : null;
    // Brand-check an ArrayBufferView via captured TypedArray/DataView slot
    // getters (never trust forged byteLength/buffer properties). Returns
    // {buffer, byteOffset, byteLength, isDataView} or null.
    function brandCheckView(view) {
        if (view === null || typeof view !== "object") return null;
        let buffer;
        let byteOffset;
        let byteLength;
        let isDV = false;
        try {
            buffer = taBufferOf(view);
            byteOffset = taByteOffsetOf(view);
            byteLength = taByteLengthOf(view);
        } catch {
            try {
                buffer = dvBufferOf(view);
                byteOffset = dvByteOffsetOf(view);
                byteLength = dvByteLengthOf(view);
                isDV = true;
            } catch {
                return null;
            }
        }
        if (isSharedArrayBuffer(buffer)) return null;
        if (isDetachedBuffer(buffer)) return null;
        if (isDetachedOrOobView(view)) return null;
        return { buffer, byteOffset, byteLength, isDataView: isDV };
    }
    function bytesPerElementOf(view, info) {
        if (info.isDataView) return 1;
        try {
            const tag = taTagOf(view);
            const ctors = bootProtos.typedArrayCtors;
            const ctor = tag !== undefined && ctors ? ctors[tag] : null;
            const bpe = ctor && typeof ctor.BYTES_PER_ELEMENT === "number" ? ctor.BYTES_PER_ELEMENT : 1;
            return bpe > 0 ? bpe : 1;
        } catch {
            return 1;
        }
    }
    function sliceViewToCount(view, info, count) {
        if (info.isDataView) {
            return new streamDataViewCtor(info.buffer, info.byteOffset, count);
        }
        try {
            const tag = taTagOf(view);
            const ctors = bootProtos.typedArrayCtors;
            const ctor = tag !== undefined && ctors ? ctors[tag] : null;
            if (ctor && typeof ctor.BYTES_PER_ELEMENT === "number" && ctor.BYTES_PER_ELEMENT > 0) {
                return new ctor(info.buffer, info.byteOffset, mathTrunc(count / ctor.BYTES_PER_ELEMENT));
            }
        } catch { /* fall through to Uint8 slice */ }
        return uint8ViewSlice(view, 0, count);
    }
    function copyBytesFresh(bytes) {
        const len = taByteLengthOf(bytes);
        const out = new streamUint8Array(len);
        if (len > 0) typedArraySet(out, uint8ViewSlice(bytes, 0, len), 0);
        return out;
    }

    function readStreamOptionProp(obj, key) {
        return getPrototypeOf(obj) === streamObjectPrototype ? ownOpt(obj, key) : obj[key];
    }

    class ByteLengthQueuingStrategy {
        constructor(init) {
            const hwmRaw = init && typeof init === "object"
                ? readStreamOptionProp(init, "highWaterMark")
                : undefined;
            if (hwmRaw === undefined) {
                throw new makeTypeError("ByteLengthQueuingStrategy requires { highWaterMark }");
            }
            this.highWaterMark = Number(hwmRaw);
        }

        size(chunk) {
            return chunk.byteLength;
        }
    }

    class CountQueuingStrategy {
        constructor(init) {
            const hwmRaw = init && typeof init === "object"
                ? readStreamOptionProp(init, "highWaterMark")
                : undefined;
            if (hwmRaw === undefined) {
                throw new makeTypeError("CountQueuingStrategy requires { highWaterMark }");
            }
            this.highWaterMark = Number(hwmRaw);
        }

        size() {
            return 1;
        }
    }

    function extractStrategy(strategy, defaultHwm) {
        if (strategy === undefined || strategy === null) {
            return { highWaterMark: defaultHwm, size: () => 1 };
        }
        if (typeof strategy !== "object" && typeof strategy !== "function") {
            throw new makeTypeError("strategy must be an object");
        }
        const rawHwm = readStreamOptionProp(strategy, "highWaterMark");
        const hwm = rawHwm === undefined ? defaultHwm : Number(rawHwm);
        if (streamNumberIsNaN(hwm) || hwm < 0) {
            throw new makeRangeError("highWaterMark must be a non-negative number");
        }
        const rawSize = readStreamOptionProp(strategy, "size");
        const sizeFn = rawSize === undefined ? () => 1 : rawSize;
        if (typeof sizeFn !== "function") {
            throw new makeTypeError("strategy.size must be a function");
        }
        let isByteLengthStrategy = false;
        try { isByteLengthStrategy = strategy instanceof ByteLengthQueuingStrategy; } catch { isByteLengthStrategy = false; }
        return { highWaterMark: hwm, size: sizeFn, byteLengthStrategy: isByteLengthStrategy };
    }

    const kStreamConstruct = Symbol("streamInternal");
    // Internal (non-public) teardown hook for transformers created by
    // this module itself (CompressionStream/DecompressionStream):
    // `TransformStream` has no public cancel/abort hook for the
    // transformer, so the readable-cancel and writable-abort paths
    // below invoke a teardown callback registered for that transformer
    // when present. Registration lives in a module-private WeakMap
    // keyed by the transformer object, using boot-captured
    // `WeakMap.prototype.get/set/delete` — there is NO property
    // lookup (symbol or otherwise) on the transformer, so a guest
    // `Proxy` passed to `new TransformStream(proxy)` can never
    // capture or observe any internal hook.
    const transformInternalTeardownMap = new makeWeakMap();
    const transformInternalTeardownGet = fnCallBind(WeakMap.prototype.get);
    const transformInternalTeardownSet = fnCallBind(WeakMap.prototype.set);
    const transformInternalTeardownDelete = fnCallBind(WeakMap.prototype.delete);
    const readableStreamStates = new makeWeakMap();
    const readableControllerStates = new makeWeakMap();
    const readableReaderStates = new makeWeakMap();
    const writableStreamStates = new makeWeakMap();
    const writableControllerStates = new makeWeakMap();
    const writableWriterStates = new makeWeakMap();
    const writableSignalStates = new makeWeakMap();
    const transformControllerStates = new makeWeakMap();
    const byobRequestState = new makeWeakMap();
    // The byte-controller respond logic lives in the closure-private
    // `byobControllerRespond` / `byobControllerRespondWithNewView`
    // helpers below. The public prototype methods are strictly 1-arg
    // and delegate with no expected-view/request-state; only a
    // `ReadableStreamBYOBRequest` (whose state is closure-private)
    // passes its expected view and request state, so guest code cannot
    // forge them through the public signatures. Replacing the
    // prototype methods from guest code therefore cannot hijack an
    // in-flight request either.
    let capturedReadableEnqueue = null;
    const streamSetAdd = fnCallBind(makeSet.prototype.add);
    const streamSetDelete = fnCallBind(makeSet.prototype.delete);
    const streamSetForEach = fnCallBind(makeSet.prototype.forEach);

    function getReadableState(stream) {
        return stream && typeof stream === "object" ? weakMapGet(readableStreamStates, stream) : undefined;
    }

    function getReadableControllerState(ctrl) {
        return ctrl && typeof ctrl === "object" ? weakMapGet(readableControllerStates, ctrl) : undefined;
    }

    function getReadableReaderState(reader) {
        return reader && typeof reader === "object" ? weakMapGet(readableReaderStates, reader) : undefined;
    }

    function getWritableState(stream) {
        return stream && typeof stream === "object" ? weakMapGet(writableStreamStates, stream) : undefined;
    }

    function getWritableControllerState(ctrl) {
        return ctrl && typeof ctrl === "object" ? weakMapGet(writableControllerStates, ctrl) : undefined;
    }

    function getWritableWriterState(writer) {
        return writer && typeof writer === "object" ? weakMapGet(writableWriterStates, writer) : undefined;
    }

    function getWritableSignalState(sig) {
        return sig && typeof sig === "object" ? weakMapGet(writableSignalStates, sig) : undefined;
    }

    function getTransformControllerState(ctrl) {
        return ctrl && typeof ctrl === "object" ? weakMapGet(transformControllerStates, ctrl) : undefined;
    }

    function createFifo() {
        const q = objectCreate(null);
        q.head = null;
        q.tail = null;
        q.length = 0;
        return q;
    }

    function fifoPush(q, value) {
        const node = objectCreate(null);
        node.value = value;
        node.next = null;
        if (q.tail === null) {
            q.head = node;
            q.tail = node;
        } else {
            q.tail.next = node;
            q.tail = node;
        }
        q.length += 1;
    }

    function fifoShift(q) {
        const head = q.head;
        if (head === null) return undefined;
        q.head = head.next;
        if (q.head === null) {
            q.tail = null;
        }
        q.length -= 1;
        return head.value;
    }

    function fifoClear(q) {
        q.head = null;
        q.tail = null;
        q.length = 0;
    }

    function fifoPeek(q) {
        return q.head === null ? undefined : q.head.value;
    }

    function fifoRemoveValue(q, value) {
        let prev = null;
        let node = q.head;
        while (node !== null) {
            if (node.value === value) {
                const next = node.next;
                if (prev === null) q.head = next; else prev.next = next;
                if (q.tail === node) q.tail = prev;
                q.length -= 1;
                return true;
            }
            prev = node;
            node = node.next;
        }
        return false;
    }

    function byobOldestPending(rs) {
        if (!rs || !rs.byobPendingViews) return null;
        const head = fifoPeek(rs.byobPendingViews);
        return head === undefined ? null : head;
    }

    function getByobRequestState(request) {
        return request !== null
            && (typeof request === "object" || typeof request === "function")
            ? weakMapGet(byobRequestState, request)
            : undefined;
    }

    // Invalidate the cached `ReadableStreamBYOBRequest` for `view` (if
    // any): its `view` becomes `null` and the controller cache drops it,
    // so `controller.byobRequest` next mints a request for the following
    // pending view. Called from every pending-view removal path, which
    // covers direct `controller.respond()`/`respondWithNewView()` calls
    // as well as reads settling through the reader.
    function invalidateByobRequestForView(rs, view) {
        if (!rs) return;
        const cached = rs.byobCachedRequest;
        if (!cached || rs.byobCachedView !== view) return;
        const state = getByobRequestState(cached);
        if (state) state.view = null;
        rs.byobCachedRequest = null;
        rs.byobCachedView = null;
    }

    function invalidateAllByobRequests(rs) {
        if (!rs) return;
        const cached = rs.byobCachedRequest;
        if (!cached) return;
        const state = getByobRequestState(cached);
        if (state) state.view = null;
        rs.byobCachedRequest = null;
        rs.byobCachedView = null;
    }

    function byobRemovePending(rs, view) {
        if (!rs || !rs.byobPendingViews) return;
        invalidateByobRequestForView(rs, view);
        fifoRemoveValue(rs.byobPendingViews, view);
    }

    function byobClearPending(rs) {
        if (!rs || !rs.byobPendingViews) return;
        invalidateAllByobRequests(rs);
        fifoClear(rs.byobPendingViews);
    }

    // Serialized BYOB execution: only the active read owns a super.read()
    // loop (and any partial remainder bytes); later reads wait in
    // rs.byobReadQueue so their bytes can never be stolen by an older
    // read's next loop iteration. External teardown (error/releaseLock/
    // cancel) schedules a drain that settles queued reads once the active
    // read settles, preserving FIFO settlement order.
    function byobScheduleQueueReject(rs, err) {
        if (!rs || !rs.byobReadQueue || rs.byobReadQueue.length === 0) return;
        if (rs.byobDrainReject || rs.byobDrainDone) return;
        rs.byobDrainReject = true;
        rs.byobDrainErr = err;
    }

    function byobScheduleQueueDone(rs) {
        if (!rs || !rs.byobReadQueue || rs.byobReadQueue.length === 0) return;
        if (rs.byobDrainReject || rs.byobDrainDone) return;
        rs.byobDrainDone = true;
    }

    function byobSettleQueuedReject(rs, err) {
        if (!rs || !rs.byobReadQueue) return;
        while (rs.byobReadQueue.length > 0) {
            const job = fifoShift(rs.byobReadQueue);
            byobRemovePending(rs, job.view);
            if (job.reject) {
                try { job.reject(err); } catch { /* ignore */ }
            }
        }
    }

    function byobSettleQueuedDone(rs) {
        if (!rs || !rs.byobReadQueue) return;
        while (rs.byobReadQueue.length > 0) {
            const job = fifoShift(rs.byobReadQueue);
            byobRemovePending(rs, job.view);
            if (!job.resolve) continue;
            const liveInfo = brandCheckView(job.view);
            if (liveInfo === null || liveInfo.byteLength === 0) {
                if (job.reject) {
                    try { job.reject(new makeTypeError("BYOB view is detached or out of bounds")); } catch { /* ignore */ }
                }
            } else {
                try { job.resolve({ value: sliceViewToCount(job.view, liveInfo, 0), done: true }); } catch { /* ignore */ }
            }
        }
    }

    function byobWatchAttempt(rs, job, attempt) {
        streamPromiseThen(attempt,
            (value) => { byobFinishActive(rs, job, value, false); },
            (err) => { byobFinishActive(rs, job, err, true); });
    }

    function byobFinishActive(rs, job, valueOrErr, isReject) {
        try {
            if (rs.byobActiveJob === job) rs.byobActiveJob = null;
            rs.byobReading = false;
            byobRemovePending(rs, job.view);
            if (job.resolve && job.reject) {
                if (isReject) {
                    try { job.reject(valueOrErr); } catch { /* ignore */ }
                } else {
                    try { job.resolve(valueOrErr); } catch { /* ignore */ }
                }
            }
            if (rs.byobDrainReject) {
                const drainErr = rs.byobDrainErr;
                rs.byobDrainReject = false;
                rs.byobDrainErr = null;
                rs.byobDrainDone = false;
                byobSettleQueuedReject(rs, drainErr);
                return;
            }
            if (rs.byobDrainDone) {
                rs.byobDrainDone = false;
                byobSettleQueuedDone(rs);
                return;
            }
            byobDrainNext(rs);
        } catch { /* ignore */ }
    }

    function byobDrainNext(rs) {
        if (!rs || rs.byobReading) return;
        if (!rs.byobReadQueue || rs.byobReadQueue.length === 0) return;
        if (rs.byobDrainReject || rs.byobDrainDone) {
            if (rs.byobDrainReject) {
                const drainErr = rs.byobDrainErr;
                rs.byobDrainReject = false;
                rs.byobDrainErr = null;
                byobSettleQueuedReject(rs, drainErr);
            } else {
                rs.byobDrainDone = false;
                byobSettleQueuedDone(rs);
            }
            return;
        }
        const job = fifoShift(rs.byobReadQueue);
        rs.byobReading = true;
        rs.byobActiveJob = job;
        let attempt;
        try {
            attempt = job.run();
        } catch (err) {
            attempt = streamPromiseReject(err);
        }
        byobWatchAttempt(rs, job, attempt);
    }

    class ReadableStreamDefaultController {
        constructor(streamState, token) {
            if (token !== kStreamConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            weakMapSet(readableControllerStates, this, streamState);
        }

        get desiredSize() {
            const s = getReadableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.state === "errored") return null;
            if (s.state === "closed") return 0;
            return s.highWaterMark - s.queueTotalSize;
        }

        close() {
            const s = getReadableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.closeRequested || s.state !== "readable") {
                throw new makeTypeError("Cannot close ReadableStream in current state");
            }
            s.closeRequested = true;
            if (s.queue.length === 0) {
                s.finishClose();
            }
        }

        enqueue(chunk) {
            const s = getReadableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.closeRequested || s.state !== "readable") {
                throw new makeTypeError("Cannot enqueue into ReadableStream in current state");
            }
            if (s.readRequests.length > 0) {
                const req = fifoShift(s.readRequests);
                req.resolve({ value: chunk, done: false });
                s.callPullIfNeeded();
                return;
            }
            let chunkSize;
            try {
                if (s.type === "bytes") {
                    const info = brandCheckView(chunk);
                    if (info !== null) {
                        chunkSize = info.byteLength;
                    } else if (isRealArrayBuffer(chunk) && !isSharedArrayBuffer(chunk)) {
                        chunkSize = abByteLengthOf(chunk);
                    } else if (typeof chunk === "string") {
                        chunkSize = chunk.length;
                    } else {
                        throw new makeTypeError("Byte stream chunks must be ArrayBufferViews");
                    }
                } else {
                    const sizeFn = s.sizeAlgorithm;
                    chunkSize = Number(streamReflectApply(sizeFn, undefined, [chunk]));
                    if (!numberIsFinite(chunkSize) || chunkSize < 0) {
                        throw new makeRangeError("Invalid chunk size");
                    }
                }
            } catch (err) {
                this.error(err);
                throw err;
            }
            fifoPush(s.queue, { value: chunk, size: chunkSize });
            s.queueTotalSize += chunkSize;
        }

        error(e) {
            const s = getReadableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.state !== "readable") return;
            fifoClear(s.queue);
            s.queueTotalSize = 0;
            s.state = "errored";
            s.storedError = e;
            while (s.readRequests.length > 0) {
                fifoShift(s.readRequests).reject(e);
            }
            if (s.readerState) {
                s.readerState.byobRemainder = null;
                byobScheduleQueueReject(s.readerState, e);
                byobClearPending(s.readerState);
                s.readerState.rejectClosed(e);
            }
        }
    }

    function cancelReadableState(s, reason) {
        s.disturbed = true;
        if (s.state === "closed") return streamPromiseResolve(undefined);
        if (s.state === "errored") return streamPromiseReject(s.storedError);
        fifoClear(s.queue);
        s.queueTotalSize = 0;
        if (s.readerState) {
            s.readerState.byobRemainder = null;
            byobScheduleQueueDone(s.readerState);
            byobClearPending(s.readerState);
        }
        s.finishClose();
        if (s.cancelFn) {
            const cancelFn = s.cancelFn;
            const cancelSrc = s.underlyingSource;
            return streamPromiseThen(
                streamPromiseThen(streamPromiseResolve(), () => streamReflectApply(cancelFn, cancelSrc, [reason])),
                () => undefined,
            );
        }
        return streamPromiseResolve(undefined);
    }

    class ReadableStreamDefaultReader {
        constructor(stream) {
            const s = getReadableState(stream);
            if (!s) {
                throw new makeTypeError("ReadableStreamDefaultReader requires a ReadableStream");
            }
            if (s.reader !== null || s.readerState !== null) {
                throw new makeTypeError("ReadableStream is already locked");
            }
            // Publish owner identity before any Promise allocation/reaction so
            // reentrant `getReader()` attempts always observe the stream locked.
            s.reader = this;
            let resolveClosedRaw;
            let rejectClosedRaw;
            let closedSettled = false;
            let readerStateRef = null;
            const resolveClosed = (v) => {
                if (closedSettled) return;
                closedSettled = true;
                if (readerStateRef) readerStateRef.closedSettled = true;
                resolveClosedRaw(v);
            };
            const rejectClosed = (e) => {
                if (closedSettled) return;
                closedSettled = true;
                if (readerStateRef) readerStateRef.closedSettled = true;
                rejectClosedRaw(e);
            };
            try {
                const closedPromise = new makeStreamPromise((resolve, reject) => {
                    resolveClosedRaw = resolve;
                    rejectClosedRaw = reject;
                });
                // Prevent unhandled rejection noise unless caller observes reader.closed.
                silenceRejection(closedPromise);
                const readerState = {
                    streamState: s,
                    closedPromise,
                    resolveClosed,
                    rejectClosed,
                    closedSettled,
                    byobRemainder: null,
                    byobPendingViews: createFifo(),
                    byobReadQueue: createFifo(),
                    byobReading: false,
                    byobActiveJob: null,
                    byobDrainReject: false,
                    byobDrainErr: null,
                    byobDrainDone: false,
                };
                readerStateRef = readerState;
                s.readerState = readerState;
                weakMapSet(readableReaderStates, this, readerState);
                if (s.state === "closed") {
                    resolveClosed(undefined);
                } else if (s.state === "errored") {
                    rejectClosed(s.storedError);
                }
            } catch (err) {
                s.reader = null;
                s.readerState = null;
                throw err;
            }
        }

        get closed() {
            const rs = getReadableReaderState(this);
            if (!rs) {
                return streamPromiseReject(new makeTypeError("Illegal invocation"));
            }
            if (rs.closedPromise === null) {
                const p = streamPromiseReject(new makeTypeError("Reader lock has been released"));
                silenceRejection(p);
                rs.closedPromise = p;
            }
            return rs.closedPromise;
        }

        read() {
            const rs = getReadableReaderState(this);
            if (!rs) {
                return streamPromiseReject(new makeTypeError("Illegal invocation"));
            }
            const s = rs.streamState;
            if (!s || s.reader !== this) {
                return streamPromiseReject(new makeTypeError("Reader lock has been released"));
            }
            s.disturbed = true;
            if (s.state === "errored") {
                return streamPromiseReject(s.storedError);
            }
            if (s.queue.length > 0) {
                const entry = fifoShift(s.queue);
                s.queueTotalSize -= entry.size;
                if (s.closeRequested && s.queue.length === 0) {
                    s.finishClose();
                } else {
                    s.callPullIfNeeded();
                }
                return streamPromiseResolve({ value: entry.value, done: false });
            }
            if (s.state === "closed" && !(rs.byobRemainder && rs.byobRemainder.byteLength > 0)) {
                return streamPromiseResolve({ value: undefined, done: true });
            }
            return new makeStreamPromise((resolve, reject) => {
                fifoPush(s.readRequests, { resolve, reject });
                s.callPullIfNeeded();
            });
        }

        cancel(reason) {
            const rs = getReadableReaderState(this);
            if (!rs) {
                return streamPromiseReject(new makeTypeError("Illegal invocation"));
            }
            const s = rs.streamState;
            if (!s || s.reader !== this) {
                return streamPromiseReject(new makeTypeError("Reader lock has been released"));
            }
            rs.byobRemainder = null;
            byobClearPending(rs);
            return cancelReadableState(s, reason);
        }

        releaseLock() {
            const rs = getReadableReaderState(this);
            if (!rs) {
                throw new makeTypeError("Illegal invocation");
            }
            const s = rs.streamState;
            if (!s) return;
            if (s.reader !== this) {
                throw new makeTypeError("Reader lock is not owned by this reader");
            }
            const releaseErr = new makeTypeError("Cannot release lock while read requests are pending");
            if (s.readRequests.length > 0) {
                while (s.readRequests.length > 0) {
                    fifoShift(s.readRequests).reject(releaseErr);
                }
            }
            byobScheduleQueueReject(rs, releaseErr);
            rs.byobRemainder = null;
            byobClearPending(rs);
            s.reader = null;
            s.readerState = null;
            rs.streamState = null;
            {
                const rejErr = new makeTypeError("Reader lock has been released");
                if (rs.closedSettled) {
                    rs.closedPromise = null;
                } else if (rs.rejectClosed) {
                    try { rs.rejectClosed(rejErr); } catch { /* ignore */ }
                }
            }
        }
    }

    class ReadableStreamBYOBReader extends ReadableStreamDefaultReader {
        read(view) {
            const rs = getReadableReaderState(this);
            if (!rs) {
                return streamPromiseReject(new makeTypeError("Illegal invocation"));
            }
            const s = rs.streamState;
            if (!s || s.reader !== this) {
                return streamPromiseReject(new makeTypeError("Reader lock has been released"));
            }
            // Validate eagerly at entry: an invalid/detached/empty view
            // rejects synchronously (as a rejected promise) and never
            // enters the queue or the pending-views FIFO.
            const info = brandCheckView(view);
            if (info === null || info.byteLength === 0) {
                return streamPromiseReject(new makeTypeError("read() requires a non-empty ArrayBufferView"));
            }
            if (!rs.byobReadQueue) rs.byobReadQueue = createFifo();
            if (rs.byobReading === undefined) rs.byobReading = false;
            // Push at entry so byobRequest.view (the oldest pending view)
            // always reflects the active oldest read; queued reads keep
            // FIFO order behind it without owning a super.read() loop.
            fifoPush(rs.byobPendingViews, view);
            const job = {
                view,
                run: null,
                resolve: null,
                reject: null,
            };
            job.run = () => {
                const finishFrom = (srcInfo, srcView) => {
                    byobRemovePending(rs, view);
                    // Re-validate the destination AFTER await: it may have been
                    // detached or shrunk while the read was pending. Never lose
                    // the dequeued bytes: stash them as the BYOB remainder.
                    const liveInfo = brandCheckView(view);
                    let source = srcView;
                    const buffered = rs.byobRemainder;
                    if (buffered && buffered.byteLength > 0) {
                        const merged = new streamUint8Array(buffered.byteLength + source.byteLength);
                        typedArraySet(merged, buffered, 0);
                        typedArraySet(merged, source, buffered.byteLength);
                        source = merged;
                    }
                    if (liveInfo === null || liveInfo.byteLength === 0) {
                        rs.byobRemainder = source.byteLength > 0 ? copyBytesFresh(source) : null;
                        return streamPromiseReject(new makeTypeError("BYOB view is detached or out of bounds"));
                    }
                    const bpe = bytesPerElementOf(view, liveInfo);
                    let count = mathMin(liveInfo.byteLength, source.byteLength);
                    if (bpe > 1) count -= count % bpe;
                    if (count > 0) {
                        try {
                            const liveDest = new streamUint8Array(liveInfo.buffer, liveInfo.byteOffset, liveInfo.byteLength);
                            typedArraySet(liveDest, uint8ViewSlice(source, 0, count), 0);
                        } catch {
                            // Destination became unusable mid-write: keep the
                            // dequeued bytes for a later read.
                            rs.byobRemainder = copyBytesFresh(source);
                            return streamPromiseReject(new makeTypeError("BYOB view is detached or out of bounds"));
                        }
                    }
                    rs.byobRemainder = count < source.byteLength ? copyBytesFresh(uint8ViewSlice(source, count)) : null;
                    const resultObj = { value: sliceViewToCount(view, liveInfo, count), done: false };
                    if (s.closeRequested && s.queue.length === 0 && !(rs.byobRemainder && rs.byobRemainder.byteLength > 0)) {
                        s.finishClose();
                    }
                    return resultObj;
                };
                // Remainder fast paths are evaluated at activation time
                // (a queued read must observe the remainder left by the
                // read ahead of it, not the state at its entry), with a
                // fresh view check: a view shrunk/detached while queued
                // skips the fast paths and rejects via finishFrom/done.
                const liveAtStart = brandCheckView(view);
                if (s.state === "errored") {
                    byobRemovePending(rs, view);
                    return streamPromiseReject(s.storedError);
                }
                if (liveAtStart === null || liveAtStart.byteLength === 0) {
                    byobRemovePending(rs, view);
                    return streamPromiseReject(new makeTypeError("BYOB view is detached or out of bounds"));
                }
                const bpeInitial = bytesPerElementOf(view, liveAtStart);
                if (rs.byobRemainder && rs.byobRemainder.byteLength > 0 && rs.byobRemainder.byteLength >= bpeInitial) {
                    return streamPromiseResolve(finishFrom(null, new streamUint8Array(0)));
                }
                if (rs.byobRemainder && rs.byobRemainder.byteLength > 0 && rs.byobRemainder.byteLength < bpeInitial
                    && s.queue.length === 0 && (s.state === "closed" || s.closeRequested)) {
                    rs.byobRemainder = null;
                    byobRemovePending(rs, view);
                    try { s.finishClose(); } catch { /* ignore */ }
                    return streamPromiseReject(new makeTypeError("BYOB read: unaligned partial element at EOF"));
                }
                const attemptRead = () => streamPromiseThen(super.read(), (res) => {
                    if (res.done) {
                        byobRemovePending(rs, view);
                        if (rs.byobRemainder && rs.byobRemainder.byteLength > 0) {
                            const doneInfo = brandCheckView(view);
                            if (doneInfo !== null && doneInfo.byteLength > 0 && rs.byobRemainder.byteLength < bytesPerElementOf(view, doneInfo)) {
                                rs.byobRemainder = null;
                                try { s.finishClose(); } catch { /* ignore */ }
                                return streamPromiseReject(new makeTypeError("BYOB read: unaligned partial element at EOF"));
                            }
                            return finishFrom(null, new streamUint8Array(0));
                        }
                        const liveInfo = brandCheckView(view);
                        if (liveInfo === null || liveInfo.byteLength === 0) {
                            return streamPromiseReject(new makeTypeError("BYOB view is detached or out of bounds"));
                        }
                        return { value: sliceViewToCount(view, liveInfo, 0), done: true };
                    }
                    const chunk = res.value;
                    const chunkInfo = brandCheckView(chunk);
                    if (chunkInfo === null) {
                        byobRemovePending(rs, view);
                        return streamPromiseReject(new makeTypeError("BYOB read requires Uint8Array chunks"));
                    }
                    let chunkView;
                    try {
                        chunkView = chunkInfo.isDataView
                            ? new streamUint8Array(chunkInfo.buffer, chunkInfo.byteOffset, chunkInfo.byteLength)
                            : new streamUint8Array(taBufferOf(chunk), taByteOffsetOf(chunk), taByteLengthOf(chunk));
                    } catch {
                        byobRemovePending(rs, view);
                        return streamPromiseReject(new makeTypeError("BYOB read requires Uint8Array chunks"));
                    }
                    // Unaligned chunk (combined remainder + chunk < 1 element):
                    // keep this same read(view) pending, stash merged bytes as
                    // the remainder, and loop on super.read() until a full
                    // element arrives or EOF -- never resolve an empty view.
                    // A view shrunk to zero bytes (resizable ArrayBuffer)
                    // skips the counting loop and falls through to
                    // finishFrom's out-of-bounds rejection instead of
                    // looping over the remainder and wiping it at EOF.
                    const liveForCount = brandCheckView(view);
                    if (liveForCount !== null && liveForCount.byteLength > 0) {
                        const bpeNow = bytesPerElementOf(view, liveForCount);
                        const bufferedLen = rs.byobRemainder && rs.byobRemainder.byteLength > 0
                            ? rs.byobRemainder.byteLength
                            : 0;
                        const combinedLen = bufferedLen + chunkView.byteLength;
                        let countNow = mathMin(liveForCount.byteLength, combinedLen);
                        if (bpeNow > 1) countNow -= countNow % bpeNow;
                        if (countNow === 0) {
                            if (bufferedLen > 0) {
                                const merged = new streamUint8Array(combinedLen);
                                typedArraySet(merged, rs.byobRemainder, 0);
                                if (chunkView.byteLength > 0) typedArraySet(merged, chunkView, bufferedLen);
                                rs.byobRemainder = merged;
                            } else if (combinedLen > 0) {
                                rs.byobRemainder = copyBytesFresh(chunkView);
                            } else {
                                rs.byobRemainder = null;
                            }
                            if (combinedLen > 0 && s.queue.length === 0
                                && (s.state === "closed" || s.closeRequested)) {
                                rs.byobRemainder = null;
                                byobRemovePending(rs, view);
                                try { s.finishClose(); } catch { /* ignore */ }
                                return streamPromiseReject(new makeTypeError("BYOB read: unaligned partial element at EOF"));
                            }
                            return attemptRead();
                        }
                    }
                    return finishFrom(chunkInfo, chunkView);
                }, (err) => {
                    byobRemovePending(rs, view);
                    rs.byobRemainder = null;
                    return streamPromiseReject(err);
                });
                return attemptRead();
            };
            if (!rs.byobReading) {
                rs.byobReading = true;
                rs.byobActiveJob = job;
                let attempt;
                try {
                    attempt = job.run();
                } catch (err) {
                    attempt = streamPromiseReject(err);
                }
                byobWatchAttempt(rs, job, attempt);
                return attempt;
            }
            const queuedPromise = new makeStreamPromise((resolve, reject) => {
                job.resolve = resolve;
                job.reject = reject;
            });
            silenceRejection(queuedPromise);
            fifoPush(rs.byobReadQueue, job);
            return queuedPromise;
        }
    }

    class ReadableStreamBYOBRequest {
        constructor(controller, view, token) {
            if (token !== kStreamConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            weakMapSet(byobRequestState, this, { __proto__: null, controller, view });
        }

        get view() {
            const state = getByobRequestState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.view;
        }

        respond(bytesWritten) {
            const state = getByobRequestState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const expectedView = state.view;
            if (expectedView === null) {
                throw new makeTypeError("BYOB request has already been responded to");
            }
            // The byte-controller helper coerces bytesWritten first, then
            // re-verifies expectedView against both this request state and
            // the pending queue before clearing state.view and settling.
            byobControllerRespond(state.controller, bytesWritten, expectedView, state);
        }

        respondWithNewView(view) {
            const state = getByobRequestState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const expectedView = state.view;
            if (expectedView === null) {
                throw new makeTypeError("BYOB request has already been responded to");
            }
            byobControllerRespondWithNewView(state.controller, view, expectedView, state);
        }
    }

    streamDefineProperty(ReadableStreamBYOBRequest.prototype, Symbol.toStringTag, {
        __proto__: null,
        value: "ReadableStreamBYOBRequest",
        writable: false,
        enumerable: false,
        configurable: true,
    });

    // Closure-private respond helpers: `expectedView`/`requestState`
    // are only ever supplied by `ReadableStreamBYOBRequest` from its
    // WeakMap-held state. The public 1-arg prototype methods below
    // delegate with both undefined.
    function byobControllerRespond(ctrl, bytesWritten, expectedViewArg, requestStateArg) {
        const s = getReadableControllerState(ctrl);
        if (!s || !s.readerState) {
            throw new makeTypeError("respond() called with no outstanding BYOB request");
        }
        const rs = s.readerState;
        const expectedView = expectedViewArg !== undefined ? expectedViewArg : byobOldestPending(rs);
        // Coerce FIRST with the boot-captured Number: a re-entrant
        // valueOf() may already have consumed expectedView (settling
        // this request and clearing its view), in which case the
        // re-verification below throws instead of consuming the next
        // pending view.
        const n = streamNumber(bytesWritten);
        if (!streamNumberIsFinite(n) || n < 0 || mathTrunc(n) !== n) {
            throw new makeTypeError("respond() requires a non-negative integer byte count");
        }
        if (expectedView === null || expectedView === undefined
            || byobOldestPending(rs) !== expectedView
            || (requestStateArg && requestStateArg.view !== expectedView)) {
            throw new makeTypeError("BYOB request has already been responded to");
        }
        const info = brandCheckView(expectedView);
        if (info === null) {
            throw new makeTypeError("BYOB view is detached or out of bounds");
        }
        if (n > info.byteLength) {
            throw new makeRangeError("respond() byte count exceeds the BYOB request size");
        }
        if (n === 0) {
            if (s.state !== "closed") {
                throw new makeTypeError("respond(0) is only valid on a closed byte stream");
            }
            byobRemovePending(rs, expectedView);
            if (requestStateArg) requestStateArg.view = null;
            if (s.readRequests.length > 0) {
                const closedReq = fifoShift(s.readRequests);
                closedReq.resolve({ value: new streamUint8Array(0), done: true });
                s.callPullIfNeeded();
            }
            return;
        }
        if (s.state !== "readable") {
            throw new makeTypeError("Cannot respond on a closed BYOB stream");
        }
        const hasReadRequest = s.readRequests.length > 0;
        if (!hasReadRequest && s.closeRequested) {
            throw new makeTypeError("Cannot respond on a closed BYOB stream");
        }
        byobRemovePending(rs, expectedView);
        if (requestStateArg) requestStateArg.view = null;
        const chunk = new streamUint8Array(info.buffer, info.byteOffset, n);
        if (hasReadRequest) {
            const req = fifoShift(s.readRequests);
            req.resolve({ value: chunk, done: false });
            s.callPullIfNeeded();
            return;
        }
        // No queued read request (respond raced ahead of read registration):
        // enqueue the filled bytes so the pending BYOB read fulfills.
        capturedReadableEnqueue(ctrl, chunk);
    }

    function byobControllerRespondWithNewView(ctrl, view, expectedViewArg, requestStateArg) {
        const s = getReadableControllerState(ctrl);
        if (!s || !s.readerState) {
            throw new makeTypeError("respondWithNewView() called with no outstanding BYOB request");
        }
        const rs = s.readerState;
        const expectedView = expectedViewArg !== undefined ? expectedViewArg : byobOldestPending(rs);
        if (expectedView === null || expectedView === undefined || byobOldestPending(rs) !== expectedView) {
            throw new makeTypeError("respondWithNewView() called with no outstanding BYOB request");
        }
        const pendingInfo = brandCheckView(expectedView);
        if (pendingInfo === null) {
            throw new makeTypeError("BYOB view is detached or out of bounds");
        }
        const viewInfo = brandCheckView(view);
        if (viewInfo === null) {
            throw new makeTypeError("respondWithNewView() requires an ArrayBufferView");
        }
        if (viewInfo.byteLength === 0) {
            throw new makeTypeError("respondWithNewView() requires a non-empty ArrayBufferView");
        }
        if (viewInfo.byteLength > pendingInfo.byteLength) {
            throw new makeTypeError("respondWithNewView() view exceeds the BYOB request size");
        }
        if (viewInfo.byteOffset !== pendingInfo.byteOffset) {
            throw new makeTypeError("respondWithNewView() view byteOffset must match the BYOB request");
        }
        if (viewInfo.buffer !== pendingInfo.buffer) {
            throw new makeTypeError("respondWithNewView() view must be backed by the BYOB request buffer");
        }
        if (s.state !== "readable" || s.closeRequested) {
            throw new makeTypeError("Cannot respond on a closed BYOB stream");
        }
        // Snapshot a fixed-length copy of exactly the responded bytes
        // before settling: a resizable ArrayBuffer growing (or a
        // length-tracking view over it) between respondWithNewView()
        // and read delivery can never exceed pendingInfo.byteLength.
        let snapshot;
        try {
            const srcView = new streamUint8Array(viewInfo.buffer, viewInfo.byteOffset, viewInfo.byteLength);
            snapshot = new streamUint8Array(viewInfo.byteLength);
            if (viewInfo.byteLength > 0) typedArraySet(snapshot, srcView, 0);
        } catch {
            throw new makeTypeError("respondWithNewView() requires an ArrayBufferView");
        }
        if (byobOldestPending(rs) !== expectedView
            || (requestStateArg && requestStateArg.view !== expectedView)) {
            throw new makeTypeError("BYOB request has already been responded to");
        }
        byobRemovePending(rs, expectedView);
        if (requestStateArg) requestStateArg.view = null;
        capturedReadableEnqueue(ctrl, snapshot);
    }

    class ReadableByteStreamController extends ReadableStreamDefaultController {
        get byobRequest() {
            const s = getReadableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (!s.readerState) return null;
            const pending = byobOldestPending(s.readerState);
            if (!pending) return null;
            const rs = s.readerState;
            const cached = rs.byobCachedRequest;
            if (cached) {
                if (rs.byobCachedView === pending) {
                    const cachedState = getByobRequestState(cached);
                    if (cachedState && cachedState.view === pending) return cached;
                }
                // Stale cache entry for a settled/superseded request.
                invalidateAllByobRequests(rs);
            }
            const request = new ReadableStreamBYOBRequest(this, pending, kStreamConstruct);
            rs.byobCachedRequest = request;
            rs.byobCachedView = pending;
            return request;
        }

        respond(bytesWritten) {
            byobControllerRespond(this, bytesWritten, undefined, undefined);
        }

        respondWithNewView(view) {
            byobControllerRespondWithNewView(this, view, undefined, undefined);
        }
    }

    capturedReadableEnqueue = fnCallBind(ReadableStreamDefaultController.prototype.enqueue);

    class ReadableStream {
        constructor(underlyingSource = undefined, strategy = undefined) {
            const src = underlyingSource && typeof underlyingSource === "object"
                ? underlyingSource
                : objectCreate(null);
            const strat = extractStrategy(strategy, 1);
            const rawStreamType = readStreamOptionProp(src, "type");
            const rawPull = readStreamOptionProp(src, "pull");
            const rawCancel = readStreamOptionProp(src, "cancel");
            const rawStart = readStreamOptionProp(src, "start");
            const stateObj = {
                state: "readable",
                disturbed: false,
                closeRequested: false,
                storedError: undefined,
                queue: createFifo(),
                queueTotalSize: 0,
                readRequests: createFifo(),
                reader: null,
                readerState: null,
                pulling: false,
                pullAgain: false,
                started: false,
                type: typeof rawStreamType === "string" ? rawStreamType : undefined,
                highWaterMark: strat.highWaterMark,
                sizeAlgorithm: strat.size,
                pullFn: typeof rawPull === "function" ? rawPull : null,
                cancelFn: typeof rawCancel === "function" ? rawCancel : null,
                underlyingSource: src,
                controller: null,
                finishClose() {
                    if (this.state !== "readable") return;
                    const rem = this.readerState ? this.readerState.byobRemainder : null;
                    if (rem && rem.byteLength > 0 && this.queue.length === 0 && this.readRequests.length > 0) {
                        // Wake a pending BYOB read loop immediately: it will
                        // observe done:true with the unaligned remainder,
                        // clear it, re-call finishClose(), and reject.
                        this.closeRequested = true;
                        while (this.readRequests.length > 0) {
                            fifoShift(this.readRequests).resolve({ value: undefined, done: true });
                        }
                        return;
                    }
                    if ((rem && rem.byteLength > 0) || this.queue.length > 0) {
                        this.closeRequested = true;
                        return;
                    }
                    // WHATWG/Node.js byte-stream close with an outstanding
                    // BYOB request: mark the stream closed (so
                    // `reader.closed` settles and `respond(0)` validates)
                    // but PRESERVE the active pending request -- do not
                    // clear it and do not settle its read request. The
                    // source's `req.respond(0)` then resolves the pending
                    // read with `{ value: Uint8Array(0), done: true }`,
                    // while `respond(n > 0)` throws without consuming it.
                    // A detached/shrunk-to-zero pending view is not
                    // preserved: normal close settles its read so the
                    // BYOB loop can reject it as out of bounds. With no
                    // pending request, close completes immediately below.
                    const pendingView = this.readerState ? byobOldestPending(this.readerState) : null;
                    const pendingInfo = pendingView ? brandCheckView(pendingView) : null;
                    if (pendingInfo !== null && pendingInfo.byteLength > 0) {
                        this.state = "closed";
                        if (this.readerState) {
                            this.readerState.resolveClosed(undefined);
                        }
                        return;
                    }
                    this.state = "closed";
                    if (this.readerState) {
                        byobClearPending(this.readerState);
                    }
                    while (this.readRequests.length > 0) {
                        fifoShift(this.readRequests).resolve({ value: undefined, done: true });
                    }
                    if (this.readerState) {
                        this.readerState.resolveClosed(undefined);
                    }
                },
                callPullIfNeeded() {
                    if (!this.started || this.state !== "readable" || this.closeRequested || !this.pullFn) return;
                    const desired = this.highWaterMark - this.queueTotalSize;
                    if (desired <= 0 && this.readRequests.length === 0) return;
                    if (this.pulling) {
                        this.pullAgain = true;
                        return;
                    }
                    this.pulling = true;
                    const pullFn = this.pullFn;
                    const pullSrc = this.underlyingSource;
                    const ctrl = this.controller;
                    streamPromiseThen(
                        streamPromiseThen(streamPromiseResolve(), () => streamReflectApply(pullFn, pullSrc, [ctrl])),
                        () => {
                            this.pulling = false;
                            if (this.pullAgain) {
                                this.pullAgain = false;
                                this.callPullIfNeeded();
                            }
                        },
                        (err) => {
                            this.pulling = false;
                            ctrl.error(err);
                        },
                    );
                },
            };
            const controller = stateObj.type === "bytes"
                ? new ReadableByteStreamController(stateObj, kStreamConstruct)
                : new ReadableStreamDefaultController(stateObj, kStreamConstruct);
            stateObj.controller = controller;
            weakMapSet(readableStreamStates, this, stateObj);

            if (typeof rawStart === "function") {
                streamPromiseThen(
                    streamPromiseThen(streamPromiseResolve(), () => streamReflectApply(rawStart, src, [controller])),
                    () => {
                        stateObj.started = true;
                        stateObj.callPullIfNeeded();
                    },
                    (err) => {
                        controller.error(err);
                    },
                );
            } else {
                stateObj.started = true;
                scheduleMicrotask(() => stateObj.callPullIfNeeded());
            }
        }

        get locked() {
            const s = getReadableState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            return s.reader !== null || s.readerState !== null;
        }

        getReader(options) {
            const mode = options && typeof options === "object" ? readStreamOptionProp(options, "mode") : undefined;
            if (mode !== undefined && mode !== "default" && mode !== "byob") {
                throw new makeTypeError("Invalid reader mode");
            }
            if (mode === "byob") {
                const s = getReadableState(this);
                if (!s || s.type !== "bytes") {
                    throw new makeTypeError("ReadableStreamBYOBReader can only be used with a byte stream");
                }
                return new ReadableStreamBYOBReader(this);
            }
            return new ReadableStreamDefaultReader(this);
        }

        cancel(reason) {
            const s = getReadableState(this);
            if (!s) {
                return streamPromiseReject(new makeTypeError("Illegal invocation"));
            }
            if (s.reader !== null || s.readerState !== null) {
                return streamPromiseReject(new makeTypeError("Cannot cancel a locked ReadableStream"));
            }
            return cancelReadableState(s, reason);
        }

        tee() {
            const reader = this.getReader();
            let reading = false;
            let readAgain = false;
            let canceled1 = false;
            let canceled2 = false;
            let reason1;
            let reason2;
            let c1;
            let c2;
            let resolveCancel;
            const cancelPromise = new makeStreamPromise((r) => { resolveCancel = r; });

            function pullAll() {
                if (reading) {
                    readAgain = true;
                    return streamPromiseResolve();
                }
                reading = true;
                return streamPromiseThen(
                    reader.read(),
                    (res) => {
                        reading = false;
                        if (res.done) {
                            if (!canceled1) c1.close();
                            if (!canceled2) c2.close();
                            return;
                        }
                        if (!canceled1) c1.enqueue(res.value);
                        if (!canceled2) c2.enqueue(res.value);
                        if (readAgain) {
                            readAgain = false;
                            return pullAll();
                        }
                        return undefined;
                    },
                    (err) => {
                        reading = false;
                        if (!canceled1) c1.error(err);
                        if (!canceled2) c2.error(err);
                    },
                );
            }

            const s1 = new ReadableStream({
                start(ctrl) { c1 = ctrl; },
                pull() { return pullAll(); },
                cancel(r) {
                    canceled1 = true;
                    reason1 = r;
                    if (canceled2) {
                        resolveCancel(reader.cancel([reason1, reason2]));
                    }
                    return cancelPromise;
                },
            });
            const s2 = new ReadableStream({
                start(ctrl) { c2 = ctrl; },
                pull() { return pullAll(); },
                cancel(r) {
                    canceled2 = true;
                    reason2 = r;
                    if (canceled1) {
                        resolveCancel(reader.cancel([reason1, reason2]));
                    }
                    return cancelPromise;
                },
            });
            return [s1, s2];
        }

        async pipeTo(destination, options = {}) {
            if (getWritableState(destination) === undefined) {
                throw new makeTypeError("destination must be a WritableStream");
            }
            if (getReadableState(this) === undefined) {
                throw new makeTypeError("Illegal invocation");
            }
            if (this.locked || destination.locked) {
                throw new makeTypeError("Cannot pipe locked streams");
            }
            const opts = options && typeof options === "object" ? options : {};
            const preventClose = Boolean(readStreamOptionProp(opts, "preventClose"));
            const preventAbort = Boolean(readStreamOptionProp(opts, "preventAbort"));
            const preventCancel = Boolean(readStreamOptionProp(opts, "preventCancel"));
            const signal = readStreamOptionProp(opts, "signal");
            if (signal && signal.aborted) {
                const reason = signal.reason !== undefined ? signal.reason : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                if (!preventAbort) { try { await destination.abort(reason); } catch { /* ignore */ } }
                if (!preventCancel) { try { await this.cancel(reason); } catch { /* ignore */ } }
                throw reason;
            }
            const reader = this.getReader();
            const writer = destination.getWriter();
            let abortReason;
            let abortedMidPipe = false;
            let rejectAbort = null;
            const abortPromise = new makeStreamPromise((_resolve, reject) => { rejectAbort = reject; });
            silenceRejection(abortPromise);
            let abortPromiseCaptured = null;
            let cancelPromiseCaptured = null;
            const onAbortSignal = () => {
                if (abortedMidPipe) return;
                abortedMidPipe = true;
                abortReason = signal && signal.reason !== undefined
                    ? signal.reason
                    : new makeTypeError("The operation was aborted");
                if (!preventAbort) {
                    try {
                        abortPromiseCaptured = writer.abort(abortReason);
                        silenceRejection(abortPromiseCaptured);
                    } catch { /* ignore */ }
                }
                if (!preventCancel) {
                    try {
                        cancelPromiseCaptured = reader.cancel(abortReason);
                        silenceRejection(cancelPromiseCaptured);
                    } catch { /* ignore */ }
                }
                if (rejectAbort) rejectAbort(abortReason);
            };
            let abortUnsub = null;
            let usedAbortAlgorithm = false;
            if (signal) {
                try {
                    const wf = webFetchExports;
                    if (wf && typeof wf.subscribeAbortAlgorithm === "function") {
                        abortUnsub = wf.subscribeAbortAlgorithm(signal, onAbortSignal);
                        if (abortUnsub !== null && abortUnsub !== undefined) usedAbortAlgorithm = true;
                    }
                } catch {
                    abortUnsub = null;
                    usedAbortAlgorithm = false;
                }
                if (!usedAbortAlgorithm && signal && typeof signal.addEventListener === "function") {
                    signal.addEventListener("abort", onAbortSignal, { once: true });
                }
            }
            const raceAbort = (promise) => new makeStreamPromise((resolve, reject) => {
                let settled = false;
                streamPromiseThen(promise,
                    (v) => { if (!settled) { settled = true; resolve(v); } },
                    (e) => { if (!settled) { settled = true; reject(e); } });
                streamPromiseThen(abortPromise, undefined,
                    (e) => { if (!settled) { settled = true; reject(e); } });
            });
            try {
                while (true) {
                    const { value, done } = await raceAbort(reader.read());
                    if (abortedMidPipe) throw abortReason;
                    if (done) {
                        if (!preventClose) await raceAbort(writer.close());
                        break;
                    }
                    await raceAbort(writer.ready);
                    if (abortedMidPipe) throw abortReason;
                    await raceAbort(writer.write(value));
                }
            } catch (err) {
                if (abortedMidPipe) {
                    if (abortPromiseCaptured !== null) { try { await abortPromiseCaptured; } catch { /* ignore */ } }
                    if (cancelPromiseCaptured !== null) { try { await cancelPromiseCaptured; } catch { /* ignore */ } }
                } else {
                    if (!preventAbort) { try { await writer.abort(err); } catch { /* ignore */ } }
                    if (!preventCancel) { try { await reader.cancel(err); } catch { /* ignore */ } }
                }
                throw err;
            } finally {
                if (abortUnsub !== null && abortUnsub !== undefined) {
                    try { abortUnsub(); } catch { /* ignore */ }
                } else if (signal && typeof signal.removeEventListener === "function") {
                    try { signal.removeEventListener("abort", onAbortSignal); } catch { /* ignore */ }
                }
                try { reader.releaseLock(); } catch { /* already released */ }
                try { writer.releaseLock(); } catch { /* already released */ }
            }
        }

        pipeThrough(transform, options) {
            if (!transform || typeof transform !== "object" || !transform.writable || !transform.readable) {
                throw new makeTypeError("pipeThrough requires { readable, writable }");
            }
            silenceRejection(this.pipeTo(transform.writable, options));
            return transform.readable;
        }

        values(options) {
            const preventCancel = Boolean(options && typeof options === "object" ? readStreamOptionProp(options, "preventCancel") : false);
            const reader = this.getReader();
            let done = false;
            return {
                async next() {
                    if (done) return { value: undefined, done: true };
                    try {
                        const res = await reader.read();
                        if (res.done) {
                            done = true;
                            try { reader.releaseLock(); } catch { /* ignore */ }
                        }
                        return res;
                    } catch (err) {
                        done = true;
                        try { reader.releaseLock(); } catch { /* ignore */ }
                        throw err;
                    }
                },
                async return(value) {
                    if (!done) {
                        done = true;
                        try {
                            if (!preventCancel) await reader.cancel(value);
                        } finally {
                            try { reader.releaseLock(); } catch { /* ignore */ }
                        }
                    }
                    return { value, done: true };
                },
                [Symbol.asyncIterator]() {
                    return this;
                },
            };
        }

        [Symbol.asyncIterator]() {
            return this.values();
        }

        static from(iterable) {
            const iter = typeof iterable[Symbol.asyncIterator] === "function"
                ? iterable[Symbol.asyncIterator]()
                : iterable[Symbol.iterator]();
            return new ReadableStream({
                async pull(controller) {
                    const { value, done } = await iter.next();
                    if (done) controller.close();
                    else controller.enqueue(value);
                },
                async cancel(reason) {
                    if (typeof iter.return === "function") {
                        await iter.return(reason);
                    }
                },
            });
        }
    }

    class WritableStreamDefaultController {
        constructor(stateObj, token) {
            if (token !== kStreamConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            weakMapSet(writableControllerStates, this, stateObj);
            const sigState = {
                aborted: false,
                reason: undefined,
                listeners: new makeSet(),
            };
            const sig = {
                get aborted() {
                    return sigState.aborted;
                },
                get reason() {
                    return sigState.reason;
                },
                addEventListener(type, fn) {
                    if (type === "abort") streamSetAdd(sigState.listeners, fn);
                },
                removeEventListener(type, fn) {
                    if (type === "abort") streamSetDelete(sigState.listeners, fn);
                },
            };
            weakMapSet(writableSignalStates, this, { sig, sigState });
        }

        get signal() {
            const entry = weakMapGet(writableSignalStates, this);
            if (!entry) throw new makeTypeError("Illegal invocation");
            return entry.sig;
        }

        error(e) {
            const s = getWritableControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.state !== "writable") return;
            s.fail(e);
        }
    }

    function updateWritableReady(s) {
        const ws = s.writerState;
        if (!ws) return;
        if (s.state === "errored") {
            if (ws.rejectReady) {
                const rejectReady = ws.rejectReady;
                ws.rejectReady = null;
                ws.resolveReady = null;
                rejectReady(s.storedError);
            }
            ws.readyState = "rejected";
            ws.readyPromise = streamPromiseReject(s.storedError);
            silenceRejection(ws.readyPromise);
            return;
        }
        const desired = s.highWaterMark - s.inFlightSize;
        if (desired <= 0) {
            if (ws.readyState !== "pending") {
                ws.readyState = "pending";
                ws.readyPromise = new makeStreamPromise((resolve, reject) => {
                    ws.resolveReady = resolve;
                    ws.rejectReady = reject;
                });
                silenceRejection(ws.readyPromise);
            }
        } else if (ws.readyState === "pending" && ws.resolveReady) {
            const resolveReady = ws.resolveReady;
            ws.resolveReady = null;
            ws.rejectReady = null;
            ws.readyState = "resolved";
            ws.readyPromise = streamPromiseResolve(undefined);
            resolveReady(undefined);
        }
    }

    function writeWritableState(s, chunk) {
        if (s.state !== "writable") {
            return streamPromiseReject(s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed"));
        }
        let chunkSize = 0;
        try {
            chunkSize = Number(streamReflectApply(s.sizeAlgorithm, undefined, [chunk]));
            if (!streamNumberIsFinite(chunkSize) || chunkSize < 0) {
                if (s.sizeIsByteLength) {
                    // ByteLengthQueuingStrategy reports byteLength, which is
                    // undefined for non-view chunks (e.g. strings): fall
                    // back to a local length estimate for those chunks.
                    chunkSize = typeof chunk === "string"
                        ? chunk.length
                        : chunk && typeof chunk.byteLength === "number" ? chunk.byteLength : 1;
                } else {
                    throw new makeRangeError("Invalid chunk size returned by sizeAlgorithm");
                }
            }
        } catch (err) {
            s.fail(err);
            return streamPromiseReject(err);
        }
        s.inFlightSize += chunkSize;
        updateWritableReady(s);
        const next = streamPromiseThen(s.queuePromise, async () => {
            if (s.state !== "writable") {
                throw s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed");
            }
            if (s.writeFn) {
                const writeFn = s.writeFn;
                const sink = s.underlyingSink;
                await streamReflectApply(writeFn, sink, [chunk, s.controller]);
            }
        });
        let released = false;
        const releaseChunk = () => {
            if (released) return;
            released = true;
            s.inFlightSize -= chunkSize;
            if (s.inFlightSize < 0) s.inFlightSize = 0;
            updateWritableReady(s);
        };
        streamPromiseThen(next, releaseChunk, releaseChunk);
        s.queuePromise = streamPromiseCatch(next, (err) => {
            s.fail(err);
        });
        return next;
    }

    function closeWritableState(s) {
        if (s.state !== "writable") {
            return streamPromiseReject(s.state === "errored" ? s.storedError : new makeTypeError("Stream is already closed"));
        }
        const next = streamPromiseThen(s.queuePromise, async () => {
            if (s.state !== "writable") {
                throw s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed");
            }
            if (s.closeFn) {
                const closeFn = s.closeFn;
                const sink = s.underlyingSink;
                await streamReflectApply(closeFn, sink, []);
            }
            s.state = "closed";
            if (s.writerState) s.writerState.resolveClosed(undefined);
        });
        s.queuePromise = streamPromiseCatch(next, (err) => {
            s.fail(err);
        });
        return next;
    }

    function abortWritableState(s, reason) {
        if (s.state === "closed") return streamPromiseResolve(undefined);
        if (s.state === "errored") return streamPromiseReject(s.storedError);
        s.fail(reason);
        if (s.abortFn) {
            const abortFn = s.abortFn;
            const sink = s.underlyingSink;
            return streamPromiseThen(
                streamPromiseThen(streamPromiseResolve(), () => streamReflectApply(abortFn, sink, [reason])),
                () => undefined,
            );
        }
        return streamPromiseResolve(undefined);
    }

    class WritableStreamDefaultWriter {
        constructor(stream) {
            const s = getWritableState(stream);
            if (!s) {
                throw new makeTypeError("WritableStreamDefaultWriter requires a WritableStream");
            }
            if (s.writer !== null || s.writerState !== null) {
                throw new makeTypeError("WritableStream is already locked");
            }
            // Publish owner identity before any Promise allocation/reaction so
            // reentrant `getWriter()` attempts always observe the stream locked.
            s.writer = this;
            let resolveClosedRaw;
            let rejectClosedRaw;
            let closedSettled = false;
            let writerStateRef = null;
            const resolveClosed = (v) => {
                if (closedSettled) return;
                closedSettled = true;
                if (writerStateRef) writerStateRef.closedSettled = true;
                resolveClosedRaw(v);
            };
            const rejectClosed = (e) => {
                if (closedSettled) return;
                closedSettled = true;
                if (writerStateRef) writerStateRef.closedSettled = true;
                rejectClosedRaw(e);
            };
            try {
                const closedPromise = new makeStreamPromise((resolve, reject) => {
                    resolveClosedRaw = resolve;
                    rejectClosedRaw = reject;
                });
                silenceRejection(closedPromise);
                let readyPromise = streamPromiseResolve(undefined);
                if (s.state === "closed") {
                    resolveClosed(undefined);
                } else if (s.state === "errored") {
                    rejectClosed(s.storedError);
                    readyPromise = streamPromiseReject(s.storedError);
                    silenceRejection(readyPromise);
                }
                const writerState = {
                    streamState: s,
                    closedPromise,
                    readyPromise,
                    resolveClosed,
                    rejectClosed,
                    closedSettled,
                    readyState: s.state === "errored" ? "rejected" : "resolved",
                    releasedReadyErr: null,
                    resolveReady: null,
                    rejectReady: null,
                };
                writerStateRef = writerState;
                s.writerState = writerState;
                weakMapSet(writableWriterStates, this, writerState);
            } catch (err) {
                s.writer = null;
                s.writerState = null;
                throw err;
            }
        }

        get closed() {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            if (ws.closedPromise === null) {
                const p = streamPromiseReject(new makeTypeError("Writer lock has been released"));
                silenceRejection(p);
                ws.closedPromise = p;
            }
            return ws.closedPromise;
        }

        get ready() {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            if (ws.readyPromise === null) {
                const p = streamPromiseReject(ws.releasedReadyErr || new makeTypeError("Writer lock has been released"));
                silenceRejection(p);
                ws.readyPromise = p;
            }
            return ws.readyPromise;
        }

        get desiredSize() {
            const ws = getWritableWriterState(this);
            if (!ws) throw new makeTypeError("Illegal invocation");
            const s = ws.streamState;
            if (!s || s.writer !== this) return null;
            if (s.state === "errored") return null;
            if (s.state === "closed") return 0;
            return s.highWaterMark - s.inFlightSize;
        }

        write(chunk) {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            const s = ws.streamState;
            if (!s || s.writer !== this) {
                return streamPromiseReject(new makeTypeError("Writer lock has been released"));
            }
            return writeWritableState(s, chunk);
        }

        close() {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            const s = ws.streamState;
            if (!s || s.writer !== this) {
                return streamPromiseReject(new makeTypeError("Writer lock has been released"));
            }
            return closeWritableState(s);
        }

        abort(reason) {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            const s = ws.streamState;
            if (!s || s.writer !== this) {
                return streamPromiseReject(new makeTypeError("Writer lock has been released"));
            }
            return abortWritableState(s, reason);
        }

        releaseLock() {
            const ws = getWritableWriterState(this);
            if (!ws) throw new makeTypeError("Illegal invocation");
            const s = ws.streamState;
            if (!s) return;
            if (s.writer !== this) {
                throw new makeTypeError("Writer lock is not owned by this writer");
            }
            const releaseErr = new makeTypeError("Writer lock has been released");
            // Clear lock ownership BEFORE any promise creation/silencing so
            // a poisoned Promise[Symbol.species] can never leave the stream
            // locked; the rejected ready promise is materialized lazily by
            // `get ready()` from releasedReadyErr (like closedPromise).
            const rejectReady = ws.rejectReady;
            ws.rejectReady = null;
            ws.resolveReady = null;
            ws.readyState = "rejected";
            ws.readyPromise = null;
            ws.releasedReadyErr = releaseErr;
            s.writer = null;
            s.writerState = null;
            ws.streamState = null;
            if (rejectReady) {
                try { rejectReady(releaseErr); } catch { /* ignore */ }
            }
            if (ws.closedSettled) {
                ws.closedPromise = null;
            } else if (ws.rejectClosed) {
                try { ws.rejectClosed(releaseErr); } catch { /* ignore */ }
            }
        }
    }

    class WritableStream {
        constructor(underlyingSink = undefined, strategy = undefined) {
            const sink = underlyingSink && typeof underlyingSink === "object"
                ? underlyingSink
                : objectCreate(null);
            const strat = extractStrategy(strategy, 1);
            const rawWrite = readStreamOptionProp(sink, "write");
            const rawClose = readStreamOptionProp(sink, "close");
            const rawAbort = readStreamOptionProp(sink, "abort");
            const rawStart = readStreamOptionProp(sink, "start");
            const stateObj = {
                state: "writable",
                storedError: undefined,
                writer: null,
                writerState: null,
                inFlightSize: 0,
                highWaterMark: strat.highWaterMark,
                sizeAlgorithm: strat.size,
                sizeIsByteLength: Boolean(strat.byteLengthStrategy),
                writeFn: typeof rawWrite === "function" ? rawWrite : null,
                closeFn: typeof rawClose === "function" ? rawClose : null,
                abortFn: typeof rawAbort === "function" ? rawAbort : null,
                underlyingSink: sink,
                queuePromise: streamPromiseResolve(),
                controller: null,
                fail(err) {
                    if (this.state === "errored" || this.state === "closed") return;
                    this.state = "errored";
                    this.storedError = err;
                    const sigEntry = weakMapGet(writableSignalStates, this.controller);
                    const sigState = sigEntry ? sigEntry.sigState : null;
                    if (sigState) {
                        sigState.aborted = true;
                        sigState.reason = err;
                        const listenersCopy = [];
                        streamSetForEach(sigState.listeners, (fn) => {
                            defineDataProp(listenersCopy, listenersCopy.length, fn);
                        });
                        for (let i = 0; i < listenersCopy.length; i++) {
                            const listener = listenersCopy[i];
                            try {
                                streamReflectApply(listener, undefined, [{ type: "abort" }]);
                            } catch {
                                // Isolate faulty signal listeners from fail().
                            }
                        }
                    }
                    if (this.writerState) {
                        this.writerState.rejectClosed(err);
                        if (this.writerState.rejectReady) {
                            const rejectReady = this.writerState.rejectReady;
                            this.writerState.rejectReady = null;
                            this.writerState.resolveReady = null;
                            rejectReady(err);
                        }
                        this.writerState.readyState = "rejected";
                        this.writerState.readyPromise = streamPromiseReject(err);
                        silenceRejection(this.writerState.readyPromise);
                    }
                },
            };
            const controller = new WritableStreamDefaultController(stateObj, kStreamConstruct);
            stateObj.controller = controller;
            weakMapSet(writableStreamStates, this, stateObj);

            if (typeof rawStart === "function") {
                stateObj.queuePromise = streamPromiseCatch(
                    streamPromiseThen(streamPromiseResolve(), () => streamReflectApply(rawStart, sink, [controller])),
                    (err) => {
                        stateObj.fail(err);
                        throw err;
                    },
                );
                silenceRejection(stateObj.queuePromise);
            }
        }

        get locked() {
            const s = getWritableState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            return s.writer !== null || s.writerState !== null;
        }

        getWriter() {
            return new WritableStreamDefaultWriter(this);
        }

        close() {
            const s = getWritableState(this);
            if (!s) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            if (s.writer !== null || s.writerState !== null) {
                return streamPromiseReject(new makeTypeError("Cannot close a locked WritableStream"));
            }
            return closeWritableState(s);
        }

        abort(reason) {
            const s = getWritableState(this);
            if (!s) return streamPromiseReject(new makeTypeError("Illegal invocation"));
            if (s.writer !== null || s.writerState !== null) {
                return streamPromiseReject(new makeTypeError("Cannot abort a locked WritableStream"));
            }
            return abortWritableState(s, reason);
        }
    }

    class TransformStreamDefaultController {
        constructor(readableController, writableState, token, wakeBackpressureFn) {
            if (token !== kStreamConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            weakMapSet(transformControllerStates, this, {
                rc: readableController,
                ws: writableState,
                wakeBackpressure: typeof wakeBackpressureFn === "function" ? wakeBackpressureFn : null,
            });
        }

        get desiredSize() {
            const s = getTransformControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            return s.rc.desiredSize;
        }

        enqueue(chunk) {
            const s = getTransformControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            s.rc.enqueue(chunk);
        }

        error(reason) {
            const s = getTransformControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.wakeBackpressure) {
                try { s.wakeBackpressure(); } catch { /* ignore */ }
            }
            s.rc.error(reason);
            s.ws.fail(reason);
        }

        terminate() {
            const s = getTransformControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
            if (s.wakeBackpressure) {
                try { s.wakeBackpressure(); } catch { /* ignore */ }
            }
            s.rc.close();
            s.ws.fail(new makeTypeError("TransformStream terminated"));
        }
    }

    class TransformStream {
        constructor(transformer = undefined, writableStrategy = undefined, readableStrategy = undefined) {
            const tx = transformer && typeof transformer === "object"
                ? transformer
                : objectCreate(null);
            const rawStart = readStreamOptionProp(tx, "start");
            const rawTransform = readStreamOptionProp(tx, "transform");
            const rawFlush = readStreamOptionProp(tx, "flush");
            const txStart = typeof rawStart === "function" ? rawStart : null;
            const txTransform = typeof rawTransform === "function" ? rawTransform : null;
            const txFlush = typeof rawFlush === "function" ? rawFlush : null;
            let txTeardown = null;
            try {
                const rawTeardown = transformInternalTeardownGet(transformInternalTeardownMap, tx);
                if (typeof rawTeardown === "function") txTeardown = rawTeardown;
                // Consume the registration: it is single-use, taken
                // here (inside TransformStream) via the private
                // WeakMap — never by reading a property from `tx`.
                transformInternalTeardownDelete(transformInternalTeardownMap, tx);
            } catch { /* a hostile transformer must not break construction */ }
            const invokeTeardown = (reason) => {
                if (txTeardown !== null) {
                    try { streamReflectApply(txTeardown, tx, [reason]); } catch { /* ignore */ }
                }
            };
            let rc;
            let tc;
            let writableStateRef = null;
            let bpResolve = null;
            const wakeBackpressure = () => {
                if (bpResolve !== null) {
                    const resolveBp = bpResolve;
                    bpResolve = null;
                    resolveBp(undefined);
                }
            };
            const readableStream = new ReadableStream(
                {
                    start(controller) {
                        rc = controller;
                    },
                    pull(controller) {
                        let desired = null;
                        try { desired = controller.desiredSize; } catch { desired = null; }
                        const rcState = getReadableControllerState(controller);
                        const hasReadRequest = rcState !== undefined && rcState.readRequests.length > 0;
                        if (bpResolve !== null && (desired > 0 || hasReadRequest)) {
                            wakeBackpressure();
                        }
                    },
                    cancel(reason) {
                        wakeBackpressure();
                        invokeTeardown(reason);
                        if (writableStateRef !== null) {
                            writableStateRef.fail(reason);
                        }
                    },
                },
                readableStrategy,
            );
            // Boot-captured defineProperty with a null-prototype data
            // descriptor (not [[Set]]): a guest accessor setter on
            // `Object.prototype.readable` cannot intercept this.
            streamDefineProperty(this, "readable", {
                __proto__: null, value: readableStream, writable: true, enumerable: true, configurable: true,
            });
            const writableStream = new WritableStream(
                {
                    start() {
                        tc = new TransformStreamDefaultController(rc, writableStateRef, kStreamConstruct, wakeBackpressure);
                        if (txStart) {
                            let startResult;
                            try {
                                startResult = streamReflectApply(txStart, tx, [tc]);
                            } catch (err) {
                                try { tc.error(err); } catch { /* ignore */ }
                                throw err;
                            }
                            if (startResult !== null && (typeof startResult === "object" || typeof startResult === "function") && typeof startResult.then === "function") {
                                return streamPromiseCatch(streamPromiseResolve(startResult), (err) => {
                                    try { tc.error(err); } catch { /* ignore */ }
                                    throw err;
                                });
                            }
                            return startResult;
                        }
                        return undefined;
                    },
                    async write(chunk) {
                        if (rc) {
                            for (;;) {
                                if (writableStateRef && writableStateRef.state === "errored") {
                                    throw writableStateRef.storedError;
                                }
                                const rcNowState = getReadableControllerState(rc);
                                if (rcNowState !== undefined && rcNowState.state === "errored") {
                                    throw rcNowState.storedError;
                                }
                                if (rcNowState && rcNowState.state === "closed") {
                                    throw new makeTypeError("TransformStream readable is closed");
                                }
                                let desiredNow = null;
                                try { desiredNow = rc.desiredSize; } catch { desiredNow = null; }
                                if (desiredNow === null || desiredNow > 0 || (rcNowState !== undefined && rcNowState.readRequests.length > 0)) break;
                                await new makeStreamPromise((resolve) => { bpResolve = resolve; });
                            }
                        }
                        try {
                            if (txTransform) {
                                const transformResult = streamReflectApply(txTransform, tx, [chunk, tc]);
                                if (transformResult !== null && (typeof transformResult === "object" || typeof transformResult === "function") && typeof transformResult.then === "function") {
                                    await streamPromiseCatch(streamPromiseResolve(transformResult), (err) => {
                                        try { tc.error(err); } catch { /* ignore */ }
                                        throw err;
                                    });
                                }
                                return undefined;
                            }
                            tc.enqueue(chunk);
                            return undefined;
                        } catch (err) {
                            try { tc.error(err); } catch { /* readable already errored */ }
                            throw err;
                        }
                    },
                    abort(reason) {
                        wakeBackpressure();
                        invokeTeardown(reason);
                        if (rc) {
                            try { rc.error(reason); } catch { /* ignore */ }
                        }
                    },
                    async close() {
                        if (txFlush) {
                            try {
                                await streamReflectApply(txFlush, tx, [tc]);
                            } catch (err) {
                                try { tc.error(err); } catch { /* readable already errored */ }
                                throw err;
                            }
                        }
                        const rcState = getReadableControllerState(rc);
                        if (rcState && rcState.state === "readable" && !rcState.closeRequested) {
                            rc.close();
                        }
                    },
                },
                writableStrategy,
            );
            streamDefineProperty(this, "writable", {
                __proto__: null, value: writableStream, writable: true, enumerable: true, configurable: true,
            });
            writableStateRef = getWritableState(writableStream);
        }
    }

    class TextEncoderStream extends TransformStream {
        constructor() {
            if (!streamTextEncoder) {
                throw new makeTypeError("TextEncoder is not available");
            }
            const encoder = new streamTextEncoder();
            super({
                transform(chunk, controller) {
                    const text = typeof chunk === "string" ? chunk : String(chunk);
                    if (streamTextEncoderEncode !== null) {
                        controller.enqueue(streamTextEncoderEncode(encoder, text));
                    } else {
                        controller.enqueue(encoder.encode(text));
                    }
                },
            });
            this.encoding = "utf-8";
        }
    }

    class TextDecoderStream extends TransformStream {
        constructor(label = "utf-8", options = undefined) {
            if (!streamTextDecoder) {
                throw new makeTypeError("TextDecoder is not available");
            }
            let encodingLabel = label;
            let opts = options;
            // Backwards-compatible: a single options object as first argument.
            if (encodingLabel !== null && typeof encodingLabel === "object" && opts === undefined) {
                opts = encodingLabel;
                encodingLabel = readStreamOptionProp(opts, "encoding");
                if (encodingLabel === undefined) encodingLabel = "utf-8";
            }
            const optsObj = opts !== null && typeof opts === "object" ? opts : objectCreate(null);
            const fatalOpt = readStreamOptionProp(optsObj, "fatal");
            const ignoreBOMOpt = readStreamOptionProp(optsObj, "ignoreBOM");
            const decoder = new streamTextDecoder(
                encodingLabel === undefined || encodingLabel === null ? "utf-8" : encodingLabel,
                { fatal: Boolean(fatalOpt), ignoreBOM: Boolean(ignoreBOMOpt) },
            );
            const decodeFn = streamTextDecoderDecode;
            super({
                transform(chunk, controller) {
                    const text = decodeFn !== null
                        ? decodeFn(decoder, chunk, { stream: true })
                        : decoder.decode(chunk, { stream: true });
                    if (text.length > 0) controller.enqueue(text);
                },
                flush(controller) {
                    const text = decodeFn !== null
                        ? decodeFn(decoder)
                        : decoder.decode();
                    if (text.length > 0) controller.enqueue(text);
                },
            });
            try {
                this.encoding = stringToLowerCase(String(decoder.encoding));
            } catch {
                this.encoding = String(decoder.encoding).toLowerCase();
            }
        }
    }

    // -------------------------------------------------------------------------
    // CompressionStream / DecompressionStream (WHATWG Compression Streams;
    // WinterTC `common-min-api`). Each instance is a boot-captured
    // `TransformStream` (its readable/writable pair implements WHATWG
    // backpressure: writes pause while the readable queue is full
    // until a reader pulls), backed by the bounded Rust `flate2`
    // streaming table (`host.zlibStream*`, shared with `node:zlib`)
    // when the host exposes it, with a bounded one-shot sync fallback
    // on hosts without the incremental table (wasm32). Decompressors
    // are created with `reject_trailing` so trailing garbage
    // (including a second gzip member) and truncated streams error
    // instead of silently succeeding. The native handle (and its
    // slot in the web-stream cap) is released immediately on finish,
    // error, writable abort, and readable cancel — the last two via
    // the internal TransformStream teardown hook — and a
    // FinalizationRegistry destroys any handle whose owning stream
    // graph was dropped. Concurrent open web compression streams are
    // capped at `MAX_WEB_COMPRESSION_STREAMS`, leaving the rest of
    // the 4,096-entry Rust table for `node:zlib`. Input chunks must
    // be BufferSources and are snapshotted (including
    // SharedArrayBuffer views) before they cross into Rust, so later
    // mutation, detach, or resize of the caller's buffer cannot
    // affect the codec.
    // -------------------------------------------------------------------------
    const compressionStringCoerce = String;
    const compressionObjectDefineProperty = Object.defineProperty;
    const compressionSymbolToStringTag = Symbol.toStringTag;
    const compressionHost =
        typeof host !== "undefined" && host !== null &&
        (typeof host === "object" || typeof host === "function")
            ? host
            : null;
    function compressionHostFn(name) {
        if (compressionHost === null) return null;
        try {
            const fn = compressionHost[name];
            return typeof fn === "function" ? fn : null;
        } catch {
            return null;
        }
    }
    const compressionStreamCreateFn = compressionHostFn("zlibStreamCreate");
    const compressionStreamWriteFn = compressionHostFn("zlibStreamWrite");
    const compressionStreamFinishFn = compressionHostFn("zlibStreamFinish");
    const compressionStreamDestroyFn = compressionHostFn("zlibStreamDestroy");
    const compressionGzipSyncFn = compressionHostFn("zlibGzipSync");
    const compressionGunzipSyncFn = compressionHostFn("zlibGunzipSync");
    const compressionDeflateSyncFn = compressionHostFn("zlibDeflateSync");
    const compressionInflateSyncFn = compressionHostFn("zlibInflateSync");
    const compressionDeflateRawSyncFn = compressionHostFn("zlibDeflateRawSync");
    const compressionInflateRawSyncFn = compressionHostFn("zlibInflateRawSync");
    const compressionStreamingAvailable =
        compressionStreamCreateFn !== null &&
        compressionStreamWriteFn !== null &&
        compressionStreamFinishFn !== null &&
        compressionStreamDestroyFn !== null;
    const COMPRESSION_MAX_INPUT_BYTES = 1024 * 1024 * 1024;
    // Buffered (non-streaming) fallback retention cap.
    const COMPRESSION_MAX_BUFFERED_BYTES = 64 * 1024 * 1024;
    // Concurrent open web CompressionStream/DecompressionStream cap:
    // 1,024 of the 4,096 Rust `ZlibStreamTable` slots, leaving 3,072
    // reserved for `node:zlib` streams.
    const MAX_WEB_COMPRESSION_STREAMS = 1024;
    let webCompressionStreamCount = 0;
    const streamTransformStream = TransformStream;
    const compressionTypeErrorProto = TypeError.prototype;
    const compressionRangeErrorProto = RangeError.prototype;
    const compressionIsPrototypeOfFn = fnCallBind(Object.prototype.isPrototypeOf);
    const compressionHasOwnFn = fnCallBind(Object.prototype.hasOwnProperty);

    function compressionIsTypeError(err) {
        try {
            return compressionIsPrototypeOfFn(compressionTypeErrorProto, err) === true;
        } catch {
            return false;
        }
    }

    function compressionIsRangeError(err) {
        try {
            return compressionIsPrototypeOfFn(compressionRangeErrorProto, err) === true;
        } catch {
            return false;
        }
    }

    // Exactly-once slot release, shared by the explicit destroy path
    // and the FinalizationRegistry safety net: the token is the held
    // value, so neither path can decrement twice for one stream.
    function releaseCompressionSlotToken(slot) {
        if (slot !== null && slot !== undefined && !slot.released) {
            slot.released = true;
            if (slot.counted) {
                slot.counted = false;
                if (webCompressionStreamCount > 0) {
                    webCompressionStreamCount -= 1;
                }
            }
        }
    }

    const compressionFinalizationRegistry =
        typeof FinalizationRegistry === "function"
            ? new FinalizationRegistry((slot) => {
                const id = slot !== null && slot !== undefined ? slot.id : null;
                releaseCompressionSlotToken(slot);
                if (id !== null && id !== undefined && compressionStreamDestroyFn !== null) {
                    try {
                        streamReflectApply(compressionStreamDestroyFn, compressionHost, [id]);
                    } catch { /* handle already released */ }
                }
            })
            : null;
    const compressionRegistryRegister = compressionFinalizationRegistry !== null
        ? fnCallBind(compressionFinalizationRegistry.register)
        : null;
    const compressionRegistryUnregister = compressionFinalizationRegistry !== null
        ? fnCallBind(compressionFinalizationRegistry.unregister)
        : null;

    const compressionAbByteLengthFn = fnCallBind(
        Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get,
    );
    const compressionSabByteLengthFn =
        typeof SharedArrayBuffer === "function" &&
        SharedArrayBuffer.prototype !== null &&
        SharedArrayBuffer.prototype !== undefined &&
        Object.getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength") !== undefined &&
        typeof Object.getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get === "function"
            ? fnCallBind(Object.getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get)
            : null;
    const compressionUint8SetFn = fnCallBind(streamUint8Array.prototype.set);
    const compressionOwnByteLengthFn = fnCallBind(
        Object.getOwnPropertyDescriptor(getPrototypeOf(streamUint8Array.prototype), "byteLength").get,
    );
    const compressionTaBufferFn = typeof taBufferOf === "function" ? taBufferOf : null;
    const compressionTaByteOffsetFn = typeof taByteOffsetOf === "function" ? taByteOffsetOf : null;
    const compressionTaByteLengthFn = typeof taByteLengthOf === "function" ? taByteLengthOf : null;
    const compressionDvBufferFn = typeof dvBufferOf === "function" ? dvBufferOf : null;
    const compressionDvByteOffsetFn = typeof dvByteOffsetOf === "function" ? dvByteOffsetOf : null;
    const compressionDvByteLengthFn = typeof dvByteLengthOf === "function" ? dvByteLengthOf : null;
    const compressionIsRealArrayBufferFn = typeof isRealArrayBuffer === "function" ? isRealArrayBuffer : null;
    const compressionIsSharedArrayBufferFn = typeof isSharedArrayBuffer === "function" ? isSharedArrayBuffer : null;

    function compressionIsSharedBuffer(value) {
        if (compressionIsSharedArrayBufferFn !== null) {
            try {
                return compressionIsSharedArrayBufferFn(value) === true;
            } catch {
                return false;
            }
        }
        if (compressionSabByteLengthFn !== null) {
            try {
                compressionSabByteLengthFn(value);
                return true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function compressionBufferByteLength(buffer) {
        try {
            return compressionAbByteLengthFn(buffer);
        } catch { /* not an ArrayBuffer */ }
        if (compressionSabByteLengthFn !== null) {
            try {
                return compressionSabByteLengthFn(buffer);
            } catch { /* not a SharedArrayBuffer */ }
        }
        return -1;
    }

    function compressionOwnByteLength(bytes) {
        try {
            return compressionOwnByteLengthFn(bytes);
        } catch {
            return bytes !== null && bytes !== undefined && typeof bytes.byteLength === "number"
                ? bytes.byteLength
                : 0;
        }
    }

    function compressionIsView(value) {
        if (value === null || value === undefined || typeof value !== "object") return false;
        if (compressionTaBufferFn !== null) {
            try {
                compressionTaBufferFn(value);
                return true;
            } catch { /* try DataView below */ }
        }
        if (compressionDvBufferFn !== null) {
            try {
                compressionDvBufferFn(value);
                return true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function snapshotCompressionChunk(chunk) {
        let view = null;
        if (
            chunk !== null && chunk !== undefined &&
            (typeof chunk === "object" || typeof chunk === "function")
        ) {
            let buffer = null;
            let byteOffset = 0;
            let byteLength = -1;
            // Web IDL `BufferSource` is an `ArrayBuffer` or an
            // `ArrayBufferView`: a raw `SharedArrayBuffer` is neither
            // and must reject, even though views backed by one are
            // snapshotted into an owned copy below. (Some harnesses'
            // `isRealArrayBuffer` counts SABs as real, hence the
            // explicit shared check on every path.)
            if (compressionIsSharedBuffer(chunk)) {
                throw new makeTypeError("chunk must be a BufferSource (ArrayBuffer or ArrayBufferView)");
            }
            if (compressionIsRealArrayBufferFn !== null) {
                let real = false;
                try {
                    real = compressionIsRealArrayBufferFn(chunk) === true;
                } catch {
                    real = false;
                }
                if (real && !compressionIsSharedBuffer(chunk)) {
                    buffer = chunk;
                    byteOffset = 0;
                    byteLength = compressionBufferByteLength(chunk);
                }
            }
            if (buffer === null && !compressionIsSharedBuffer(chunk)) {
                const len = compressionBufferByteLength(chunk);
                if (len >= 0) {
                    buffer = chunk;
                    byteOffset = 0;
                    byteLength = len;
                }
            }
            if (buffer === null && compressionTaBufferFn !== null && compressionTaByteLengthFn !== null) {
                try {
                    buffer = compressionTaBufferFn(chunk);
                    byteOffset = compressionTaByteOffsetFn(chunk);
                    byteLength = compressionTaByteLengthFn(chunk);
                } catch {
                    buffer = null;
                    byteLength = -1;
                }
            }
            if (buffer === null && compressionDvBufferFn !== null && compressionDvByteLengthFn !== null) {
                try {
                    buffer = compressionDvBufferFn(chunk);
                    byteOffset = compressionDvByteOffsetFn(chunk);
                    byteLength = compressionDvByteLengthFn(chunk);
                } catch {
                    buffer = null;
                    byteLength = -1;
                }
            }
            if (buffer !== null && byteLength >= 0) {
                try {
                    // The fresh view validates detached / out-of-bounds /
                    // shrunk-resizable geometry against the live buffer;
                    // the species-free copy below then copies into a
                    // fresh non-shared buffer (also for
                    // SharedArrayBuffer-backed views).
                    view = new streamUint8Array(buffer, byteOffset, byteLength);
                } catch {
                    throw new makeTypeError("chunk is a detached or out-of-bounds BufferSource");
                }
            }
        }
        if (view === null) {
            throw new makeTypeError("chunk must be a BufferSource (ArrayBuffer or ArrayBufferView)");
        }
        try {
            // Species-free copy: `TypedArray.prototype.slice` would
            // consult `Uint8Array[Symbol.species]` (guest-poisonable);
            // allocate a fresh typed array and `set` from the source
            // view instead, which never touches species.
            const len = compressionOwnByteLengthFn(view);
            const out = new streamUint8Array(len);
            if (len > 0) {
                compressionUint8SetFn(out, view, 0);
            }
            return out;
        } catch {
            throw new makeTypeError("chunk is a detached or out-of-bounds BufferSource");
        }
    }

    function clearCompressionBuffer(state) {
        state.buffered = createFifo();
        state.bufferedBytes = 0;
    }

    // Drains the buffered FIFO (each chunk is shifted out exactly
    // once) into one fresh copy; the buffer is empty afterwards.
    function concatCompressionChunks(state) {
        const total = state.bufferedBytes;
        const out = new streamUint8Array(total);
        let offset = 0;
        let chunk = fifoShift(state.buffered);
        while (chunk !== undefined) {
            const len = compressionOwnByteLength(chunk);
            if (len > 0) {
                compressionUint8SetFn(out, chunk, offset);
                offset += len;
            }
            chunk = fifoShift(state.buffered);
        }
        state.bufferedBytes = 0;
        return out;
    }

    function compressionCodecError(err) {
        let message = "compression stream operation failed";
        try {
            if (
                err !== null && err !== undefined &&
                typeof err.message === "string" && err.message.length > 0
            ) {
                message = err.message;
            }
        } catch { /* keep the generic message */ }
        return new makeTypeError(message);
    }

    function compressionHostCall(fn, args) {
        return streamReflectApply(fn, compressionHost, args);
    }

    function compressionUnregister(state) {
        if (!state.registered) return;
        state.registered = false;
        if (compressionRegistryUnregister !== null) {
            try {
                compressionRegistryUnregister(compressionFinalizationRegistry, state);
            } catch { /* already unregistered */ }
        }
    }

    // Releases every resource the stream holds, exactly once:
    // unregisters the finalizer safety net, drops any buffered
    // fallback bytes, releases the web-stream slot, and destroys
    // the native Rust handle. Callers invoke this on finish, error,
    // writable abort, and readable cancel alike.
    function destroyCompressionNative(state) {
        compressionUnregister(state);
        clearCompressionBuffer(state);
        releaseCompressionSlotToken(state.slot);
        if (state.id !== null && state.id !== undefined) {
            const id = state.id;
            state.id = null;
            if (state.slot !== null && state.slot !== undefined) {
                state.slot.id = null;
            }
            if (compressionStreamDestroyFn !== null) {
                try {
                    compressionHostCall(compressionStreamDestroyFn, [id]);
                } catch { /* destroy is idempotent in the host table */ }
            }
        }
    }

    // Marks the stream destroyed and releases all resources. The
    // caller throws/returns the error itself: with TransformStream
    // backing, the thrown error is what errors both sides (via the
    // TransformStream write/close wrappers and controller.error).
    function compressionFail(state, err) {
        state.destroyed = true;
        destroyCompressionNative(state);
        return err;
    }

    function compressionProcessChunk(state, bytes) {
        if (state.mode === "streaming") {
            let produced;
            try {
                produced = compressionHostCall(compressionStreamWriteFn, [state.id, bytes]);
            } catch (err) {
                throw compressionCodecError(err);
            }
            return produced;
        }
        const len = compressionOwnByteLength(bytes);
        if (state.bufferedBytes + len > COMPRESSION_MAX_BUFFERED_BYTES) {
            clearCompressionBuffer(state);
            throw new makeRangeError("compression buffered input exceeds the maximum size");
        }
        fifoPush(state.buffered, bytes);
        state.bufferedBytes += len;
        return new streamUint8Array(0);
    }

    function compressionFlush(state) {
        if (state.mode === "streaming") {
            const id = state.id;
            state.id = null;
            if (state.slot !== null && state.slot !== undefined) {
                state.slot.id = null;
            }
            compressionUnregister(state);
            if (id === null || id === undefined) {
                return new streamUint8Array(0);
            }
            let tail;
            try {
                tail = compressionHostCall(compressionStreamFinishFn, [id]);
            } catch (err) {
                throw compressionCodecError(err);
            }
            return tail;
        }
        const all = concatCompressionChunks(state);
        clearCompressionBuffer(state);
        const total = compressionOwnByteLength(all);
        try {
            if (state.isCompress) {
                if (state.format === "gzip") {
                    return compressionHostCall(compressionGzipSyncFn, [all, undefined, undefined, undefined]);
                }
                if (state.format === "deflate") {
                    return compressionHostCall(
                        compressionDeflateSyncFn,
                        [all, undefined, undefined, undefined, undefined],
                    );
                }
                return compressionHostCall(
                    compressionDeflateRawSyncFn,
                    [all, undefined, undefined, undefined, undefined],
                );
            }
            let result;
            if (state.format === "gzip") {
                result = compressionHostCall(compressionGunzipSyncFn, [all, undefined]);
            } else if (state.format === "deflate") {
                result = compressionHostCall(
                    compressionInflateSyncFn,
                    [all, undefined, undefined, undefined],
                );
            } else {
                result = compressionHostCall(
                    compressionInflateRawSyncFn,
                    [all, undefined, undefined, undefined],
                );
            }
            let data = result;
            let consumed = total;
            if (
                result !== null && typeof result === "object" &&
                !compressionIsView(result) && compressionHasOwnFn(result, "data")
            ) {
                data = result.data;
                if (compressionHasOwnFn(result, "bytesWritten")) {
                    consumed = result.bytesWritten;
                }
            }
            if (typeof consumed !== "number" || consumed !== total) {
                throw new makeTypeError("trailing data after end of compressed stream");
            }
            if (data === null || data === undefined || !compressionIsView(data)) {
                throw new makeTypeError("decompression failed");
            }
            return data;
        } catch (err) {
            if (compressionIsTypeError(err) || compressionIsRangeError(err)) throw err;
            throw compressionCodecError(err);
        }
    }

    function validateCompressionFormat(format, label) {
        if (typeof format === "symbol") {
            throw new makeTypeError("Failed to construct '" + label + "': not a valid enum value of type CompressionFormat");
        }
        let text;
        try {
            text = compressionStringCoerce(format);
        } catch {
            throw new makeTypeError("Failed to construct '" + label + "': not a valid enum value of type CompressionFormat");
        }
        if (text === "gzip" || text === "deflate" || text === "deflate-raw") {
            return text;
        }
        throw new makeTypeError(
            "Failed to construct '" + label + "': '" + text + "' is not a valid enum value of type CompressionFormat",
        );
    }

    const compressionStreamStates = new makeWeakMap();

    function compressionStreamStateOf(stream) {
        const state = weakMapGet(compressionStreamStates, stream);
        if (state === undefined) {
            throw new makeTypeError("Illegal invocation: object is not a CompressionStream or DecompressionStream");
        }
        return state;
    }

    function initCompressionStream(instance, formatValue, isCompress, label) {
        const format = validateCompressionFormat(formatValue, label);
        const kind = isCompress
            ? (format === "gzip" ? "gzip" : format === "deflate" ? "deflate" : "deflateRaw")
            : (format === "gzip" ? "gunzip" : format === "deflate" ? "inflate" : "inflateRaw");
        const state = {
            format,
            isCompress,
            kind,
            mode: "buffered",
            id: null,
            slot: null,
            registered: false,
            buffered: createFifo(),
            bufferedBytes: 0,
            totalIn: 0,
            writableStream: null,
            readableStream: null,
            finished: false,
            destroyed: false,
        };
        // web-stream slot cap (see MAX_WEB_COMPRESSION_STREAMS)
        if (webCompressionStreamCount >= MAX_WEB_COMPRESSION_STREAMS) {
            throw new makeRangeError(label + ": too many open compression streams");
        }
        webCompressionStreamCount += 1;
        const slot = { __proto__: null, id: null, counted: true, released: false };
        state.slot = slot;
        if (compressionStreamingAvailable) {
            state.mode = "streaming";
            let id;
            try {
                id = compressionHostCall(compressionStreamCreateFn, [
                    kind, undefined, undefined, undefined, undefined, undefined, undefined,
                    isCompress ? 0 : 1,
                ]);
            } catch (err) {
                destroyCompressionNative(state);
                throw compressionCodecError(err);
            }
            state.id = id;
            slot.id = id;
        } else {
            const syncFn = isCompress
                ? (format === "gzip" ? compressionGzipSyncFn : format === "deflate" ? compressionDeflateSyncFn : compressionDeflateRawSyncFn)
                : (format === "gzip" ? compressionGunzipSyncFn : format === "deflate" ? compressionInflateSyncFn : compressionInflateRawSyncFn);
            if (syncFn === null) {
                destroyCompressionNative(state);
                throw new makeTypeError(label + " is not available in this runtime");
            }
        }
        if (compressionRegistryRegister !== null) {
            try {
                compressionRegistryRegister(compressionFinalizationRegistry, state, slot, state);
                state.registered = true;
            } catch { /* the registry is only a safety net */ }
        }
        weakMapSet(compressionStreamStates, instance, state);
        // Back the pair with a boot-captured TransformStream so the
        // readable side's backpressure pauses writes (the
        // TransformStream writable waits for a pull/read before
        // invoking `transform` while the readable queue is full)
        // instead of queueing produced chunks without bound. The
        // internal teardown hook releases the native handle and the
        // web-stream slot immediately on readable cancel and
        // writable abort; finish/error release in `flush` and in
        // the catch paths below (the TransformStream wrappers error
        // both sides when `transform`/`flush` throw).
        const compressionTransformer = {
            transform(chunk, controller) {
                if (state.destroyed || state.finished) {
                    throw new makeTypeError(label + " is closed");
                }
                let produced;
                try {
                    const bytes = snapshotCompressionChunk(chunk);
                    // Re-check after snapshotting: teardown may
                    // have run while the chunk was being copied.
                    if (state.destroyed || state.finished) {
                        throw new makeTypeError(label + " is closed");
                    }
                    const byteLength = compressionOwnByteLength(bytes);
                    if (state.totalIn + byteLength > COMPRESSION_MAX_INPUT_BYTES) {
                        throw new makeRangeError(label + " input exceeds the maximum size");
                    }
                    state.totalIn += byteLength;
                    produced = compressionProcessChunk(state, bytes);
                } catch (err) {
                    const failure = compressionIsRangeError(err) || compressionIsTypeError(err)
                        ? err
                        : compressionCodecError(err);
                    compressionFail(state, failure);
                    throw failure;
                }
                if (
                    produced !== null && produced !== undefined &&
                    compressionOwnByteLength(produced) > 0
                ) {
                    try {
                        controller.enqueue(produced);
                    } catch (err) {
                        const failure = compressionCodecError(err);
                        compressionFail(state, failure);
                        throw failure;
                    }
                }
                return undefined;
            },
            flush(controller) {
                if (state.finished) return undefined;
                state.finished = true;
                let tail;
                try {
                    tail = compressionFlush(state);
                } catch (err) {
                    const failure = compressionIsTypeError(err) || compressionIsRangeError(err)
                        ? err
                        : compressionCodecError(err);
                    compressionFail(state, failure);
                    throw failure;
                }
                destroyCompressionNative(state);
                if (
                    tail !== null && tail !== undefined &&
                    compressionOwnByteLength(tail) > 0
                ) {
                    try {
                        controller.enqueue(tail);
                    } catch (err) {
                        const failure = compressionCodecError(err);
                        compressionFail(state, failure);
                        throw failure;
                    }
                }
                return undefined;
            },
        };
        // Register the internal teardown in the module-private
        // WeakMap BEFORE constructing the TransformStream (which
        // consumes/deletes it) — no property on the transformer.
        transformInternalTeardownSet(transformInternalTeardownMap, compressionTransformer, (reason) => {
            state.destroyed = true;
            destroyCompressionNative(state);
            return undefined;
        });
        let transformStream;
        try {
            transformStream = new streamTransformStream(compressionTransformer, undefined, undefined);
        } catch (err) {
            try { transformInternalTeardownDelete(transformInternalTeardownMap, compressionTransformer); } catch { /* ignore */ }
            destroyCompressionNative(state);
            throw err;
        }
        state.readableStream = transformStream.readable;
        state.writableStream = transformStream.writable;
        return state;
    }

    class CompressionStream {
        constructor(format) {
            if (new.target === undefined) {
                throw new makeTypeError("CompressionStream constructor requires 'new'");
            }
            if (arguments.length < 1) {
                throw new makeTypeError("Failed to construct 'CompressionStream': 1 argument required, but only 0 present");
            }
            initCompressionStream(this, format, true, "CompressionStream");
        }
    }

    class DecompressionStream {
        constructor(format) {
            if (new.target === undefined) {
                throw new makeTypeError("DecompressionStream constructor requires 'new'");
            }
            if (arguments.length < 1) {
                throw new makeTypeError("Failed to construct 'DecompressionStream': 1 argument required, but only 0 present");
            }
            initCompressionStream(this, format, false, "DecompressionStream");
        }
    }

    compressionObjectDefineProperty(CompressionStream.prototype, compressionSymbolToStringTag, {
        __proto__: null, value: "CompressionStream", writable: false, enumerable: false, configurable: true,
    });
    compressionObjectDefineProperty(DecompressionStream.prototype, compressionSymbolToStringTag, {
        __proto__: null, value: "DecompressionStream", writable: false, enumerable: false, configurable: true,
    });
    compressionObjectDefineProperty(CompressionStream.prototype, "readable", {
        __proto__: null,
        configurable: true,
        enumerable: true,
        get() {
            return compressionStreamStateOf(this).readableStream;
        },
    });
    compressionObjectDefineProperty(CompressionStream.prototype, "writable", {
        __proto__: null,
        configurable: true,
        enumerable: true,
        get() {
            return compressionStreamStateOf(this).writableStream;
        },
    });
    compressionObjectDefineProperty(DecompressionStream.prototype, "readable", {
        __proto__: null,
        configurable: true,
        enumerable: true,
        get() {
            return compressionStreamStateOf(this).readableStream;
        },
    });
    compressionObjectDefineProperty(DecompressionStream.prototype, "writable", {
        __proto__: null,
        configurable: true,
        enumerable: true,
        get() {
            return compressionStreamStateOf(this).writableStream;
        },
    });

    function isReadableStreamDisturbed(stream) {
        const s = getReadableState(stream);
        return s !== undefined && s.disturbed === true;
    }

    function markReadableStreamDisturbed(stream) {
        const s = getReadableState(stream);
        if (s !== undefined) {
            s.disturbed = true;
        }
    }

    function isReadableStreamLocked(stream) {
        const s = getReadableState(stream);
        return s !== undefined && (s.reader !== null || s.readerState !== null);
    }

    function isReadableStreamOpen(stream) {
        const s = getReadableState(stream);
        return s !== undefined && s.state === "readable";
    }

    function cancelReadableStreamInternal(stream, reason) {
        const s = getReadableState(stream);
        if (!s) {
            return streamPromiseReject(new makeTypeError("Illegal invocation"));
        }
        return cancelReadableState(s, reason);
    }

    const streamWebInternals = objectFreeze({
        markReadableStreamDisturbed,
        isReadableStreamDisturbed,
        isReadableStreamLocked,
        isReadableStreamOpen,
        cancelReadableStreamInternal,
    });

    const streamWebMod = Object.freeze({
        ReadableStreamDefaultController,
        ReadableStreamDefaultReader,
        ReadableStream,
        ReadableByteStreamController,
        ReadableStreamBYOBReader,
        ReadableStreamBYOBRequest,
        WritableStreamDefaultController,
        WritableStreamDefaultWriter,
        WritableStream,
        TransformStreamDefaultController,
        TransformStream,
        TextEncoderStream,
        TextDecoderStream,
        CompressionStream,
        DecompressionStream,
        ByteLengthQueuingStrategy,
        CountQueuingStrategy,
    });
