    // -------------------------------------------------------------------------
    // node:stream/web
    // -------------------------------------------------------------------------
    const makeStreamPromise = Promise;
    const streamPromiseResolve = Promise.resolve.bind(Promise);
    const streamPromiseReject = Promise.reject.bind(Promise);
    const streamPromiseThen = fnCallBind(Promise.prototype.then);
    const streamPromiseCatch = (promise, onRejected) => streamPromiseThen(promise, undefined, onRejected);
    const streamReflectApply = Reflect.apply;
    const streamObjectPrototype = Object.prototype;
    const streamNumberIsNaN = Number.isNaN;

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
        return { highWaterMark: hwm, size: sizeFn };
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
                const sizeFn = s.sizeAlgorithm;
                chunkSize = Number(streamReflectApply(sizeFn, undefined, [chunk]));
                if (!numberIsFinite(chunkSize) || chunkSize < 0) {
                    throw new makeRangeError("Invalid chunk size");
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
            let resolveClosed;
            let rejectClosed;
            try {
                const closedPromise = new makeStreamPromise((resolve, reject) => {
                    resolveClosed = resolve;
                    rejectClosed = reject;
                });
                // Prevent unhandled rejection noise unless caller observes reader.closed.
                streamPromiseCatch(closedPromise, () => {});
                const readerState = {
                    streamState: s,
                    closedPromise,
                    resolveClosed,
                    rejectClosed,
                };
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
            if (s.state === "closed") {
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
            if (s.readRequests.length > 0) {
                const err = new makeTypeError("Cannot release lock while read requests are pending");
                while (s.readRequests.length > 0) {
                    fifoShift(s.readRequests).reject(err);
                }
            }
            s.reader = null;
            s.readerState = null;
            rs.streamState = null;
        }
    }

    class ReadableStream {
        constructor(underlyingSource = undefined, strategy = undefined) {
            const src = underlyingSource && typeof underlyingSource === "object"
                ? underlyingSource
                : objectCreate(null);
            const strat = extractStrategy(strategy, 1);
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
                highWaterMark: strat.highWaterMark,
                sizeAlgorithm: strat.size,
                pullFn: typeof rawPull === "function" ? rawPull : null,
                cancelFn: typeof rawCancel === "function" ? rawCancel : null,
                underlyingSource: src,
                controller: null,
                finishClose() {
                    if (this.state !== "readable") return;
                    this.state = "closed";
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
            const controller = new ReadableStreamDefaultController(stateObj, kStreamConstruct);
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

        getReader() {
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
            if (!(destination instanceof WritableStream)) {
                throw new makeTypeError("destination must be a WritableStream");
            }
            if (this.locked || destination.locked) {
                throw new makeTypeError("Cannot pipe locked streams");
            }
            const opts = options && typeof options === "object" ? options : {};
            const preventClose = Boolean(opts.preventClose);
            const preventAbort = Boolean(opts.preventAbort);
            const preventCancel = Boolean(opts.preventCancel);
            const signal = opts.signal;
            if (signal && signal.aborted) {
                const reason = signal.reason !== undefined ? signal.reason : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                if (!preventAbort) await streamPromiseCatch(destination.abort(reason), () => {});
                if (!preventCancel) await streamPromiseCatch(this.cancel(reason), () => {});
                throw reason;
            }
            const reader = this.getReader();
            const writer = destination.getWriter();
            try {
                while (true) {
                    const { value, done } = await reader.read();
                    if (done) {
                        if (!preventClose) await writer.close();
                        break;
                    }
                    await writer.ready;
                    await writer.write(value);
                }
            } catch (err) {
                if (!preventAbort) await streamPromiseCatch(writer.abort(err), () => {});
                if (!preventCancel) await streamPromiseCatch(reader.cancel(err), () => {});
                throw err;
            } finally {
                reader.releaseLock();
                writer.releaseLock();
            }
        }

        pipeThrough(transform, options) {
            if (!transform || typeof transform !== "object" || !transform.writable || !transform.readable) {
                throw new makeTypeError("pipeThrough requires { readable, writable }");
            }
            streamPromiseCatch(this.pipeTo(transform.writable, options), () => {});
            return transform.readable;
        }

        values(options) {
            const preventCancel = Boolean(options && typeof options === "object" && options.preventCancel);
            const reader = this.getReader();
            let done = false;
            return {
                async next() {
                    if (done) return { value: undefined, done: true };
                    const res = await reader.read();
                    if (res.done) {
                        done = true;
                        reader.releaseLock();
                    }
                    return res;
                },
                async return(value) {
                    if (!done) {
                        done = true;
                        if (!preventCancel) {
                            await reader.cancel(value);
                        }
                        reader.releaseLock();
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

    function writeWritableState(s, chunk) {
        if (s.state !== "writable") {
            return streamPromiseReject(s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed"));
        }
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
            let resolveClosed;
            let rejectClosed;
            try {
                const closedPromise = new makeStreamPromise((resolve, reject) => {
                    resolveClosed = resolve;
                    rejectClosed = reject;
                });
                streamPromiseCatch(closedPromise, () => {});
                let readyPromise = streamPromiseResolve(undefined);
                if (s.state === "closed") {
                    resolveClosed(undefined);
                } else if (s.state === "errored") {
                    rejectClosed(s.storedError);
                    readyPromise = streamPromiseReject(s.storedError);
                    streamPromiseCatch(readyPromise, () => {});
                }
                const writerState = {
                    streamState: s,
                    closedPromise,
                    readyPromise,
                    resolveClosed,
                    rejectClosed,
                };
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
            return ws.closedPromise;
        }

        get ready() {
            const ws = getWritableWriterState(this);
            if (!ws) return streamPromiseReject(new makeTypeError("Illegal invocation"));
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
            s.writer = null;
            s.writerState = null;
            ws.streamState = null;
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
                            streamReflectApply(listener, undefined, [{ type: "abort" }]);
                        }
                    }
                    if (this.writerState) {
                        this.writerState.rejectClosed(err);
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
                streamPromiseCatch(stateObj.queuePromise, () => {});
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
        constructor(readableController, writableState, token) {
            if (token !== kStreamConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            weakMapSet(transformControllerStates, this, {
                rc: readableController,
                ws: writableState,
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
            s.rc.error(reason);
            s.ws.fail(reason);
        }

        terminate() {
            const s = getTransformControllerState(this);
            if (!s) throw new makeTypeError("Illegal invocation");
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
            this.readable = new ReadableStream(
                {
                    start(controller) {
                        rc = controller;
                    },
                },
                readableStrategy,
            );
            this.writable = new WritableStream(
                {
                    start() {
                        tc = new TransformStreamDefaultController(rc, writableState, kStreamConstruct);
                        if (txStart) {
                            return streamReflectApply(txStart, tx, [tc]);
                        }
                        return undefined;
                    },
                    write(chunk) {
                        if (txTransform) {
                            return streamReflectApply(txTransform, tx, [chunk, tc]);
                        }
                        tc.enqueue(chunk);
                        return undefined;
                    },
                    async close() {
                        if (txFlush) {
                            await streamReflectApply(txFlush, tx, [tc]);
                        }
                        const rcState = getReadableControllerState(rc);
                        if (rcState && rcState.state === "readable" && !rcState.closeRequested) {
                            rc.close();
                        }
                    },
                },
                writableStrategy,
            );
            const writableState = getWritableState(this.writable);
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
        WritableStreamDefaultController,
        WritableStreamDefaultWriter,
        WritableStream,
        TransformStreamDefaultController,
        TransformStream,
        ByteLengthQueuingStrategy,
        CountQueuingStrategy,
    });
