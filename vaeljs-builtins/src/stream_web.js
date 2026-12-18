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
    const readableStreamStates = new makeWeakMap();
    const readableControllerStates = new makeWeakMap();
    const readableReaderStates = new makeWeakMap();
    const writableStreamStates = new makeWeakMap();
    const writableControllerStates = new makeWeakMap();
    const writableWriterStates = new makeWeakMap();
    const writableSignalStates = new makeWeakMap();
    const transformControllerStates = new makeWeakMap();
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

    function byobRemovePending(rs, view) {
        if (!rs || !rs.byobPendingViews) return;
        fifoRemoveValue(rs.byobPendingViews, view);
    }

    function byobClearPending(rs) {
        if (!rs || !rs.byobPendingViews) return;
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
                if (liveAtStart !== null && liveAtStart.byteLength > 0) {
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

    class ReadableByteStreamController extends ReadableStreamDefaultController {
        get byobRequest() {
            const s = getReadableControllerState(this);
            if (!s || !s.readerState) return null;
            const pending = byobOldestPending(s.readerState);
            if (!pending) return null;
            const ctrl = this;
            return {
                view: pending,
                respond(bytesWritten) { return ctrl.respond(bytesWritten); },
                respondWithNewView(view) { return ctrl.respondWithNewView(view); },
            };
        }

        respond(bytesWritten) {
            const n = Number(bytesWritten);
            if (!streamNumberIsFinite(n) || n < 0 || mathTrunc(n) !== n) {
                throw new makeTypeError("respond() requires a non-negative integer byte count");
            }
            const s = getReadableControllerState(this);
            const pending = s && s.readerState ? byobOldestPending(s.readerState) : null;
            if (!pending) {
                throw new makeTypeError("respond() called with no outstanding BYOB request");
            }
            const info = brandCheckView(pending);
            if (info === null) {
                throw new makeTypeError("BYOB view is detached or out of bounds");
            }
            if (n > info.byteLength) {
                throw new makeRangeError("respond() byte count exceeds the BYOB request size");
            }
            byobRemovePending(s.readerState, pending);
            if (s.readRequests.length > 0) {
                const req = fifoShift(s.readRequests);
                const chunk = n > 0 ? new streamUint8Array(info.buffer, info.byteOffset, n) : new streamUint8Array(0);
                req.resolve({ value: chunk, done: false });
                s.callPullIfNeeded();
                return;
            }
            // No queued read request (respond raced ahead of read registration):
            // enqueue the filled bytes so the pending BYOB read fulfills.
            if (n > 0) {
                this.enqueue(new streamUint8Array(info.buffer, info.byteOffset, n));
            }
        }

        respondWithNewView(view) {
            const s = getReadableControllerState(this);
            const pending = s && s.readerState ? byobOldestPending(s.readerState) : null;
            if (!s || !s.readerState || !pending) {
                throw new makeTypeError("respondWithNewView() called with no outstanding BYOB request");
            }
            const pendingInfo = brandCheckView(pending);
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
            byobRemovePending(s.readerState, pending);
            this.enqueue(view);
        }
    }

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
            this.readable = new ReadableStream(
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
                        if (writableStateRef !== null) {
                            writableStateRef.fail(reason);
                        }
                    },
                },
                readableStrategy,
            );
            this.writable = new WritableStream(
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
            writableStateRef = getWritableState(this.writable);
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
        WritableStreamDefaultController,
        WritableStreamDefaultWriter,
        WritableStream,
        TransformStreamDefaultController,
        TransformStream,
        TextEncoderStream,
        TextDecoderStream,
        ByteLengthQueuingStrategy,
        CountQueuingStrategy,
    });
