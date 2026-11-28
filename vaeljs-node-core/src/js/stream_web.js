    // -------------------------------------------------------------------------
    // node:stream/web
    // -------------------------------------------------------------------------
    class ByteLengthQueuingStrategy {
        constructor(init) {
            if (!init || typeof init !== "object" || init.highWaterMark === undefined) {
                throw new makeTypeError("ByteLengthQueuingStrategy requires { highWaterMark }");
            }
            this.highWaterMark = Number(init.highWaterMark);
        }

        size(chunk) {
            return chunk.byteLength;
        }
    }

    class CountQueuingStrategy {
        constructor(init) {
            if (!init || typeof init !== "object" || init.highWaterMark === undefined) {
                throw new makeTypeError("CountQueuingStrategy requires { highWaterMark }");
            }
            this.highWaterMark = Number(init.highWaterMark);
        }

        size() {
            return 1;
        }
    }

    function extractStrategy(strategy, defaultHwm) {
        if (strategy === undefined || strategy === null) {
            return { highWaterMark: defaultHwm, size: () => 1 };
        }
        const hwm = strategy.highWaterMark === undefined ? defaultHwm : Number(strategy.highWaterMark);
        if (Number.isNaN(hwm) || hwm < 0) {
            throw new makeRangeError("highWaterMark must be a non-negative number");
        }
        const sizeFn = strategy.size === undefined ? () => 1 : strategy.size;
        if (typeof sizeFn !== "function") {
            throw new makeTypeError("strategy.size must be a function");
        }
        return { highWaterMark: hwm, size: sizeFn };
    }

    const kWebState = Symbol("kWebState");

    class ReadableStreamDefaultController {
        constructor(streamState) {
            this[kWebState] = streamState;
        }

        get desiredSize() {
            const s = this[kWebState];
            if (s.state === "errored") return null;
            if (s.state === "closed") return 0;
            return s.highWaterMark - s.queueTotalSize;
        }

        close() {
            const s = this[kWebState];
            if (s.closeRequested || s.state !== "readable") {
                throw new makeTypeError("Cannot close ReadableStream in current state");
            }
            s.closeRequested = true;
            if (s.queue.length === 0) {
                s.finishClose();
            }
        }

        enqueue(chunk) {
            const s = this[kWebState];
            if (s.closeRequested || s.state !== "readable") {
                throw new makeTypeError("Cannot enqueue into ReadableStream in current state");
            }
            if (s.readRequests.length > 0) {
                const req = s.readRequests.shift();
                req.resolve({ value: chunk, done: false });
                s.callPullIfNeeded();
                return;
            }
            let chunkSize = 1;
            try {
                chunkSize = Number(s.sizeAlgorithm(chunk));
                if (!numberIsFinite(chunkSize) || chunkSize < 0) {
                    throw new makeRangeError("Invalid chunk size");
                }
            } catch (err) {
                this.error(err);
                throw err;
            }
            s.queue.push({ value: chunk, size: chunkSize });
            s.queueTotalSize += chunkSize;
        }

        error(e) {
            const s = this[kWebState];
            if (s.state !== "readable") return;
            s.queue = [];
            s.queueTotalSize = 0;
            s.state = "errored";
            s.storedError = e;
            while (s.readRequests.length > 0) {
                s.readRequests.shift().reject(e);
            }
            if (s.reader) {
                s.reader._rejectClosed(e);
            }
        }
    }

    class ReadableStreamDefaultReader {
        constructor(stream) {
            if (!(stream instanceof ReadableStream)) {
                throw new makeTypeError("ReadableStreamDefaultReader requires a ReadableStream");
            }
            const s = stream[kWebState];
            if (s.reader !== null) {
                throw new makeTypeError("ReadableStream is already locked");
            }
            this._stream = stream;
            s.reader = this;
            this._closedPromise = new Promise((resolve, reject) => {
                this._resolveClosed = resolve;
                this._rejectClosed = reject;
            });
            // Prevent unhandled rejection noise unless caller observes reader.closed.
            this._closedPromise.catch(() => {});
            if (s.state === "closed") {
                this._resolveClosed(undefined);
            } else if (s.state === "errored") {
                this._rejectClosed(s.storedError);
            }
        }

        get closed() {
            return this._closedPromise;
        }

        read() {
            if (!this._stream) {
                return Promise.reject(new makeTypeError("Reader lock has been released"));
            }
            const s = this._stream[kWebState];
            if (s.state === "errored") {
                return Promise.reject(s.storedError);
            }
            if (s.queue.length > 0) {
                const entry = s.queue.shift();
                s.queueTotalSize -= entry.size;
                if (s.closeRequested && s.queue.length === 0) {
                    s.finishClose();
                } else {
                    s.callPullIfNeeded();
                }
                return Promise.resolve({ value: entry.value, done: false });
            }
            if (s.state === "closed") {
                return Promise.resolve({ value: undefined, done: true });
            }
            return new Promise((resolve, reject) => {
                s.readRequests.push({ resolve, reject });
                s.callPullIfNeeded();
            });
        }

        cancel(reason) {
            if (!this._stream) {
                return Promise.reject(new makeTypeError("Reader lock has been released"));
            }
            return this._stream._cancelInternal(reason);
        }

        releaseLock() {
            if (!this._stream) return;
            const s = this._stream[kWebState];
            if (s.readRequests.length > 0) {
                const err = new makeTypeError("Cannot release lock while read requests are pending");
                while (s.readRequests.length > 0) {
                    s.readRequests.shift().reject(err);
                }
            }
            s.reader = null;
            this._stream = null;
        }
    }

    class ReadableStream {
        constructor(underlyingSource = {}, strategy = {}) {
            const src = underlyingSource && typeof underlyingSource === "object" ? underlyingSource : {};
            const strat = extractStrategy(strategy, 1);
            const stateObj = {
                state: "readable",
                closeRequested: false,
                storedError: undefined,
                queue: [],
                queueTotalSize: 0,
                readRequests: [],
                reader: null,
                pulling: false,
                pullAgain: false,
                started: false,
                highWaterMark: strat.highWaterMark,
                sizeAlgorithm: strat.size,
                pullFn: typeof src.pull === "function" ? src.pull.bind(src) : null,
                cancelFn: typeof src.cancel === "function" ? src.cancel.bind(src) : null,
                controller: null,
                finishClose() {
                    if (this.state !== "readable") return;
                    this.state = "closed";
                    while (this.readRequests.length > 0) {
                        this.readRequests.shift().resolve({ value: undefined, done: true });
                    }
                    if (this.reader) {
                        this.reader._resolveClosed(undefined);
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
                    Promise.resolve()
                        .then(() => this.pullFn(this.controller))
                        .then(
                            () => {
                                this.pulling = false;
                                if (this.pullAgain) {
                                    this.pullAgain = false;
                                    this.callPullIfNeeded();
                                }
                            },
                            (err) => {
                                this.pulling = false;
                                this.controller.error(err);
                            },
                        );
                },
            };
            const controller = new ReadableStreamDefaultController(stateObj);
            stateObj.controller = controller;
            this[kWebState] = stateObj;

            if (typeof src.start === "function") {
                Promise.resolve()
                    .then(() => src.start(controller))
                    .then(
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
            return this[kWebState].reader !== null;
        }

        getReader() {
            return new ReadableStreamDefaultReader(this);
        }

        _cancelInternal(reason) {
            const s = this[kWebState];
            if (s.state === "closed") return Promise.resolve(undefined);
            if (s.state === "errored") return Promise.reject(s.storedError);
            s.queue = [];
            s.queueTotalSize = 0;
            s.finishClose();
            if (s.cancelFn) {
                return Promise.resolve().then(() => s.cancelFn(reason)).then(() => undefined);
            }
            return Promise.resolve(undefined);
        }

        cancel(reason) {
            if (this.locked) {
                return Promise.reject(new makeTypeError("Cannot cancel a locked ReadableStream"));
            }
            return this._cancelInternal(reason);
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
            const cancelPromise = new Promise((r) => { resolveCancel = r; });

            function pullAll() {
                if (reading) {
                    readAgain = true;
                    return Promise.resolve();
                }
                reading = true;
                return reader.read().then(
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
                if (!preventAbort) await destination.abort(reason).catch(() => {});
                if (!preventCancel) await this.cancel(reason).catch(() => {});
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
                if (!preventAbort) await writer.abort(err).catch(() => {});
                if (!preventCancel) await reader.cancel(err).catch(() => {});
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
            this.pipeTo(transform.writable, options).catch(() => {});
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
        constructor(stateObj) {
            this[kWebState] = stateObj;
            this._signal = {
                aborted: false,
                reason: undefined,
                _listeners: [],
                addEventListener(type, fn) {
                    if (type === "abort") this._listeners.push(fn);
                },
                removeEventListener(type, fn) {
                    if (type === "abort") {
                        this._listeners = this._listeners.filter((l) => l !== fn);
                    }
                },
            };
        }

        get signal() {
            return this._signal;
        }

        error(e) {
            const s = this[kWebState];
            if (s.state !== "writable") return;
            s.fail(e);
        }
    }

    class WritableStreamDefaultWriter {
        constructor(stream) {
            if (!(stream instanceof WritableStream)) {
                throw new makeTypeError("WritableStreamDefaultWriter requires a WritableStream");
            }
            const s = stream[kWebState];
            if (s.writer !== null) {
                throw new makeTypeError("WritableStream is already locked");
            }
            this._stream = stream;
            s.writer = this;
            this._closedPromise = new Promise((resolve, reject) => {
                this._resolveClosed = resolve;
                this._rejectClosed = reject;
            });
            this._closedPromise.catch(() => {});
            this._readyPromise = Promise.resolve(undefined);
            if (s.state === "closed") {
                this._resolveClosed(undefined);
            } else if (s.state === "errored") {
                this._rejectClosed(s.storedError);
                this._readyPromise = Promise.reject(s.storedError);
                this._readyPromise.catch(() => {});
            }
        }

        get closed() { return this._closedPromise; }
        get ready() { return this._readyPromise; }
        get desiredSize() {
            if (!this._stream) return null;
            const s = this._stream[kWebState];
            if (s.state === "errored") return null;
            if (s.state === "closed") return 0;
            return s.highWaterMark - s.inFlightSize;
        }

        write(chunk) {
            if (!this._stream) {
                return Promise.reject(new makeTypeError("Writer lock has been released"));
            }
            return this._stream._writeInternal(chunk);
        }

        close() {
            if (!this._stream) {
                return Promise.reject(new makeTypeError("Writer lock has been released"));
            }
            return this._stream._closeInternal();
        }

        abort(reason) {
            if (!this._stream) {
                return Promise.reject(new makeTypeError("Writer lock has been released"));
            }
            return this._stream._abortInternal(reason);
        }

        releaseLock() {
            if (!this._stream) return;
            this._stream[kWebState].writer = null;
            this._stream = null;
        }
    }

    class WritableStream {
        constructor(underlyingSink = {}, strategy = {}) {
            const sink = underlyingSink && typeof underlyingSink === "object" ? underlyingSink : {};
            const strat = extractStrategy(strategy, 1);
            const stateObj = {
                state: "writable",
                storedError: undefined,
                writer: null,
                inFlightSize: 0,
                highWaterMark: strat.highWaterMark,
                sizeAlgorithm: strat.size,
                writeFn: typeof sink.write === "function" ? sink.write.bind(sink) : null,
                closeFn: typeof sink.close === "function" ? sink.close.bind(sink) : null,
                abortFn: typeof sink.abort === "function" ? sink.abort.bind(sink) : null,
                queuePromise: Promise.resolve(),
                controller: null,
                fail(err) {
                    if (this.state === "errored" || this.state === "closed") return;
                    this.state = "errored";
                    this.storedError = err;
                    const sig = this.controller._signal;
                    sig.aborted = true;
                    sig.reason = err;
                    for (const fn of sig._listeners.slice()) fn({ type: "abort" });
                    if (this.writer) {
                        this.writer._rejectClosed(err);
                    }
                },
            };
            const controller = new WritableStreamDefaultController(stateObj);
            stateObj.controller = controller;
            this[kWebState] = stateObj;

            if (typeof sink.start === "function") {
                stateObj.queuePromise = Promise.resolve()
                    .then(() => sink.start(controller))
                    .catch((err) => {
                        stateObj.fail(err);
                        throw err;
                    });
                stateObj.queuePromise.catch(() => {});
            }
        }

        get locked() {
            return this[kWebState].writer !== null;
        }

        getWriter() {
            return new WritableStreamDefaultWriter(this);
        }

        _writeInternal(chunk) {
            const s = this[kWebState];
            if (s.state !== "writable") {
                return Promise.reject(s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed"));
            }
            const next = s.queuePromise.then(async () => {
                if (s.state !== "writable") {
                    throw s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed");
                }
                if (s.writeFn) {
                    await s.writeFn(chunk, s.controller);
                }
            });
            s.queuePromise = next.catch((err) => {
                s.fail(err);
            });
            return next;
        }

        _closeInternal() {
            const s = this[kWebState];
            if (s.state !== "writable") {
                return Promise.reject(s.state === "errored" ? s.storedError : new makeTypeError("Stream is already closed"));
            }
            const next = s.queuePromise.then(async () => {
                if (s.state !== "writable") {
                    throw s.state === "errored" ? s.storedError : new makeTypeError("Stream is closed");
                }
                if (s.closeFn) {
                    await s.closeFn();
                }
                s.state = "closed";
                if (s.writer) s.writer._resolveClosed(undefined);
            });
            s.queuePromise = next.catch((err) => {
                s.fail(err);
            });
            return next;
        }

        _abortInternal(reason) {
            const s = this[kWebState];
            if (s.state === "closed") return Promise.resolve(undefined);
            if (s.state === "errored") return Promise.reject(s.storedError);
            s.fail(reason);
            if (s.abortFn) {
                return Promise.resolve().then(() => s.abortFn(reason)).then(() => undefined);
            }
            return Promise.resolve(undefined);
        }

        close() {
            if (this.locked) {
                return Promise.reject(new makeTypeError("Cannot close a locked WritableStream"));
            }
            return this._closeInternal();
        }

        abort(reason) {
            if (this.locked) {
                return Promise.reject(new makeTypeError("Cannot abort a locked WritableStream"));
            }
            return this._abortInternal(reason);
        }
    }

    class TransformStreamDefaultController {
        constructor(readableController, writableState) {
            this._rc = readableController;
            this._ws = writableState;
        }

        get desiredSize() {
            return this._rc.desiredSize;
        }

        enqueue(chunk) {
            this._rc.enqueue(chunk);
        }

        error(reason) {
            this._rc.error(reason);
            this._ws.fail(reason);
        }

        terminate() {
            this._rc.close();
            this._ws.fail(new makeTypeError("TransformStream terminated"));
        }
    }

    class TransformStream {
        constructor(transformer = {}, writableStrategy = {}, readableStrategy = {}) {
            const tx = transformer && typeof transformer === "object" ? transformer : {};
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
                        tc = new TransformStreamDefaultController(rc, writableState);
                        if (typeof tx.start === "function") {
                            return tx.start(tc);
                        }
                        return undefined;
                    },
                    write(chunk) {
                        if (typeof tx.transform === "function") {
                            return tx.transform(chunk, tc);
                        }
                        tc.enqueue(chunk);
                        return undefined;
                    },
                    async close() {
                        if (typeof tx.flush === "function") {
                            await tx.flush(tc);
                        }
                        if (rc[kWebState].state === "readable" && !rc[kWebState].closeRequested) {
                            rc.close();
                        }
                    },
                },
                writableStrategy,
            );
            const writableState = this.writable[kWebState];
        }
    }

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
