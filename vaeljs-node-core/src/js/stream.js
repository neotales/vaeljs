    // -------------------------------------------------------------------------
    // node:stream, node:stream/promises, node:stream/consumers
    // -------------------------------------------------------------------------
    const kReadableState = Symbol("kReadableState");
    const kWritableState = Symbol("kWritableState");

    // Default high-water marks used by every stream constructed without an
    // explicit `highWaterMark`. Node exposes getters/setters for them
    // (`stream.getDefaultHighWaterMark` / `setDefaultHighWaterMark`) so
    // libraries such as `execa` can tune the default before constructing
    // streams.
    let defaultHighWaterMarkBytes = 16384;
    let defaultHighWaterMarkObjectMode = 16;

    function getDefaultHighWaterMark(objectMode) {
        return Boolean(objectMode) ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes;
    }

    function setDefaultHighWaterMark(objectMode, value) {
        if (typeof value !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"value\" argument must be of type number",
            );
        }
        if (!numberIsInteger(value) || value < 0) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "The value of \"value\" is out of range. It must be an integer",
            );
        }
        if (objectMode) defaultHighWaterMarkObjectMode = value;
        else defaultHighWaterMarkBytes = value;
    }

    function queueChunkSize(state, chunk) {
        if (state.objectMode) return 1;
        if (typeof chunk === "string") return chunk.length;
        if (chunk && typeof chunk.byteLength === "number") return chunk.byteLength;
        return 1;
    }

    function readableBufferCount(rs) {
        return rs.buffer.length - rs.bufferHead;
    }
    function readableBufferPeek(rs) {
        return rs.buffer[rs.bufferHead];
    }
    function readableBufferPush(rs, item) {
        rs.buffer.push(item);
        rs.bufferLength += queueChunkSize(rs, item);
    }
    function compactReadableBuffer(rs) {
        if (rs.bufferHead === rs.buffer.length) {
            rs.buffer.length = 0;
            rs.bufferHead = 0;
        } else if (rs.bufferHead > 64 && rs.bufferHead * 2 >= rs.buffer.length) {
            rs.buffer = rs.buffer.slice(rs.bufferHead);
            rs.bufferHead = 0;
        }
    }
    function notifyReadableSpace(stream, rs) {
        if (
            rs.bufferLength < rs.highWaterMark &&
            typeof rs.onBufferDrained === "function"
        ) {
            rs.onBufferDrained();
        }
    }
    function readableBufferShift(stream, rs) {
        if (rs.bufferHead >= rs.buffer.length) return undefined;
        const item = rs.buffer[rs.bufferHead];
        rs.buffer[rs.bufferHead] = undefined;
        rs.bufferHead += 1;
        rs.bufferLength -= queueChunkSize(rs, item);
        if (rs.bufferLength < 0) rs.bufferLength = 0;
        compactReadableBuffer(rs);
        notifyReadableSpace(stream, rs);
        return item;
    }
    function readableBufferUnshift(rs, item) {
        if (rs.bufferHead > 0) {
            rs.bufferHead -= 1;
            rs.buffer[rs.bufferHead] = item;
        } else {
            rs.buffer.unshift(item);
        }
        rs.bufferLength += queueChunkSize(rs, item);
    }

    function writableQueueCount(ws) {
        return ws.queue.length - ws.queueHead;
    }
    function writableQueuePush(ws, entry) {
        ws.queue.push(entry);
        ws.queueLength += queueChunkSize(ws, entry.chunk);
    }
    function compactWritableQueue(ws) {
        if (ws.queueHead === ws.queue.length) {
            ws.queue.length = 0;
            ws.queueHead = 0;
        } else if (ws.queueHead > 64 && ws.queueHead * 2 >= ws.queue.length) {
            ws.queue = ws.queue.slice(ws.queueHead);
            ws.queueHead = 0;
        }
    }
    function writableQueueShift(ws) {
        if (ws.queueHead >= ws.queue.length) return undefined;
        const entry = ws.queue[ws.queueHead];
        ws.queue[ws.queueHead] = undefined;
        ws.queueHead += 1;
        // In-flight chunk size stays in queueLength until the write callback
        // completes, so backpressure still sees the chunk being written.
        compactWritableQueue(ws);
        return entry;
    }
    function releaseWritableChunk(ws, chunk) {
        ws.queueLength -= queueChunkSize(ws, chunk);
        if (ws.queueLength < 0) ws.queueLength = 0;
    }

    // Pipe teardown is a weak hook, not an error listener. StreamImpl.emit runs
    // the hook before EventEmitter delivers "error", so once, prepend, duplicate
    // callbacks, errorMonitor, and unhandled throws stay in events.js. A pipe
    // adds no error, newListener, removeListener, or errorMonitor listeners on
    // either StreamImpl peer. Only a non-StreamImpl dest needs an error listener.
    const pipeErrorHooks = new makeWeakMap();
    const pipeWeakGet = fnCallBind(makeWeakMap.prototype.get);
    const pipeWeakSet = fnCallBind(makeWeakMap.prototype.set);
    const pipeWeakDelete = fnCallBind(makeWeakMap.prototype.delete);
    const pipeSetAdd = fnCallBind(makeSet.prototype.add);
    const pipeSetDelete = fnCallBind(makeSet.prototype.delete);
    const pipeSetForEach = fnCallBind(makeSet.prototype.forEach);

    function addPipeErrorHook(emitter, hook) {
        let hooks = pipeWeakGet(pipeErrorHooks, emitter);
        if (!hooks) {
            hooks = new makeSet();
            pipeWeakSet(pipeErrorHooks, emitter, hooks);
        }
        pipeSetAdd(hooks, hook);
    }

    function removePipeErrorHook(emitter, hook) {
        const hooks = pipeWeakGet(pipeErrorHooks, emitter);
        if (!hooks) return;
        pipeSetDelete(hooks, hook);
        if (hooks.size === 0) pipeWeakDelete(pipeErrorHooks, emitter);
    }

    class StreamImpl extends EventEmitter {
        emit(eventName, ...args) {
            if (eventName === "error") {
                const hooks = pipeWeakGet(pipeErrorHooks, this);
                if (hooks) {
                    const snapshot = [];
                    pipeSetForEach(hooks, (fn) => {
                        snapshot.push(fn);
                    });
                    for (let i = 0; i < snapshot.length; i++) snapshot[i]();
                }
            }
            return super.emit(eventName, ...args);
        }

        pipe(dest, options) {
            const src = this;
            const endOnFinish = !options || options.end !== false;
            let cleaned = false;

            function attach(target, ev, fn, prepend) {
                if (cleaned) return;
                if (prepend && typeof target.prependListener === "function") {
                    target.prependListener(ev, fn);
                } else {
                    target.on(ev, fn);
                }
                if (cleaned && typeof target.removeListener === "function") {
                    target.removeListener(ev, fn);
                }
            }

            function pauseSourceIfUnpiped() {
                const rs = src[kReadableState];
                if ((!rs || !rs.pipes || rs.pipes.length === 0) && typeof src.pause === "function") {
                    src.pause();
                }
            }
            function ondata(chunk) {
                if (dest.destroyed === true || dest.writable === false) {
                    cleanup();
                    pauseSourceIfUnpiped();
                    return;
                }
                const ok = dest.write(chunk);
                if (dest.destroyed === true || dest.writable === false) {
                    cleanup();
                    pauseSourceIfUnpiped();
                } else if (ok === false && !cleaned && typeof src.pause === "function") {
                    src.pause();
                }
            }
            function ondrain() {
                if (typeof src.resume === "function") {
                    src.resume();
                }
            }
            function onend() {
                cleanup();
                if (endOnFinish && typeof dest.end === "function") {
                    dest.end();
                }
            }
            function onclose() {
                cleanup();
            }
            const destIsStream = dest instanceof StreamImpl;
            function onPipeError() {
                cleanup();
                // A removeListener handler can pipe a replacement during cleanup.
                // Pausing afterward would freeze that pipe, and any dest still in
                // rs.pipes is still supposed to flow.
                pauseSourceIfUnpiped();
            }
            function onDestError(err) {
                if (cleaned) return;
                cleanup();
                pauseSourceIfUnpiped();
                let remaining = 0;
                try {
                    remaining = typeof dest.listenerCount === "function" ? dest.listenerCount("error") : 0;
                } catch {
                    remaining = 0;
                }
                if (remaining !== 0) return;
                if (err instanceof Error) throw err;
                const wrapped = makeNodeError(
                    makeError,
                    "ERR_UNHANDLED_ERROR",
                    `Unhandled error. (${String(err)})`,
                );
                wrapped.context = err;
                throw wrapped;
            }
            function cleanup() {
                if (cleaned) return;
                cleaned = true;
                removePipeErrorHook(src, onPipeError);
                if (destIsStream) removePipeErrorHook(dest, onPipeError);
                src.removeListener("data", ondata);
                src.removeListener("end", onend);
                src.removeListener("close", onclose);
                if (typeof dest.removeListener === "function") {
                    dest.removeListener("drain", ondrain);
                    dest.removeListener("close", onclose);
                    if (!destIsStream) dest.removeListener("error", onDestError);
                }
                const rs = src[kReadableState];
                if (rs && rs.pipes) {
                    const idx = rs.pipes.findIndex((p) => p.dest === dest && p.cleanup === cleanup);
                    if (idx !== -1) rs.pipes.splice(idx, 1);
                }
            }

            const rs = src[kReadableState];
            if (cleaned) return dest;
            if (rs && rs.pipes) {
                rs.pipes.push({ dest, cleanup });
            }
            if (cleaned) return dest;
            addPipeErrorHook(src, onPipeError);
            attach(src, "data", ondata);
            if (cleaned) return dest;
            if (destIsStream) addPipeErrorHook(dest, onPipeError);
            if (typeof dest.on === "function") {
                attach(dest, "drain", ondrain);
                attach(dest, "close", onclose);
                if (!destIsStream) {
                    attach(dest, "error", onDestError, true);
                }
            }
            if (endOnFinish) {
                attach(src, "end", onend);
            }
            attach(src, "close", onclose);
            if (cleaned) return dest;
            if (typeof dest.emit === "function") {
                dest.emit("pipe", src);
            }
            return dest;
        }
    }

    const Stream = installLegacyCallable("Stream", StreamImpl, (self) => {
        EventEmitter.call(self);
    });

    function destroyStreamCommon(stream, error, destroyImpl) {
        const rs = stream[kReadableState];
        const ws = ownOpt(stream, "_writableState");
        const alreadyDestroyed = (rs && rs.destroyed) || (ws && ws.destroyed);
        if (alreadyDestroyed) return stream;

        if (rs) {
            rs.destroyed = true;
            if (error) rs.errored = error;
        }
        if (ws) {
            ws.destroyed = true;
            if (error) ws.errored = error;
        }

        const completeDestroy = (err) => {
            const finalErr = err || error;
            if (finalErr) {
                if (rs) rs.errored = finalErr;
                if (ws) ws.errored = finalErr;
            }
            scheduleMicrotask(() => {
                if (finalErr) {
                    stream.emit("error", finalErr);
                }
                const emitClose = (rs || ws) ? Boolean((rs && rs.emitClose) || (ws && ws.emitClose)) : true;
                const closeEmitted = Boolean(ownOpt(stream, "_closeEmitted"));
                const alreadyClosed = (rs && rs.closed) || (ws && ws.closed) || closeEmitted;
                if (closeEmitted) {
                    if (rs) rs.closed = true;
                    if (ws) ws.closed = true;
                }
                if (emitClose && !alreadyClosed) {
                    if (rs) rs.closed = true;
                    if (ws) ws.closed = true;
                    stream._closeEmitted = true;
                    stream.emit("close");
                }
            });
        };

        if (typeof destroyImpl === "function") {
            destroyImpl.call(stream, error || null, completeDestroy);
        } else {
            completeDestroy(error || null);
        }
        return stream;
    }

    function initReadableState(stream, options) {
        const opts = options && typeof options === "object" ? options : {};
        const objectMode = Boolean(opts.objectMode || opts.readableObjectMode);
        stream[kReadableState] = {
            objectMode,
            highWaterMark:
                opts.readableHighWaterMark
                ?? opts.highWaterMark
                ?? (objectMode ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes),
            encoding: opts.encoding ? normalizeEncoding(opts.encoding) : null,
            emitClose: opts.emitClose !== false,
            autoDestroy: opts.autoDestroy !== false,
            buffer: [],
            bufferHead: 0,
            bufferLength: 0,
            onBufferDrained: null,
            ended: false,
            endEmitted: false,
            flowing: null,
            reading: false,
            paused: false,
            resumed: false,
            destroyed: false,
            closed: false,
            errored: null,
            consume: null,
            pipes: [],
        };
        if (typeof opts.read === "function") {
            stream._read = opts.read;
        }
        if (typeof opts.destroy === "function") {
            stream._destroy = opts.destroy;
        }
        if (opts.signal) {
            addAbortSignal(opts.signal, stream);
        }
    }

    function duplexReadyToDestroy(stream, rs) {
        // Own properties only: tests pollute Object.prototype._writableState.
        const ws = ownOpt(stream, "_writableState");
        if (!ws || rs.destroyed || ws.destroyed) return !ws && rs.endEmitted && rs.autoDestroy;
        // EOF receipt is not end delivery. If the write side finished first,
        // destroying on `ended` suppresses a queued `end` or discards buffered
        // bytes on a paused socket.
        if (ownOpt(stream, "allowHalfOpen") === false) return rs.endEmitted && ws.finished;
        return rs.endEmitted && ws.finished && (rs.autoDestroy || ws.autoDestroy);
    }

    function maybeDestroyAfterShutdown(stream, rs) {
        if (!rs || rs.destroyed || stream.destroyed) return;
        if (duplexReadyToDestroy(stream, rs)) stream.destroy();
    }

    function emitReadableEnd(stream, rs) {
        if (rs.endEmitted || rs.destroyed) return;
        rs.endEmitted = true;
        rs.flowing = false;
        stream.emit("end");
        const ws = ownOpt(stream, "_writableState");
        if (ws && ownOpt(stream, "allowHalfOpen") === false && !ws.ending && !ws.finished && !ws.destroyed) {
            stream.end();
        }
        maybeDestroyAfterShutdown(stream, rs);
    }

    function consumeReadableChunk(rs, chunk, deliver = true) {
        if (rs.consume === null || chunk === null) return chunk;
        rs.consume(chunk);
        return deliver && rs.encoding !== null && chunk instanceof Buffer
            ? chunk.toString(rs.encoding)
            : chunk;
    }

    function drainReadable(stream, rs) {
        if (rs.destroyed || rs.endEmitted) return;
        while (rs.flowing === true && readableBufferCount(rs) > 0 && (stream.listenerCount("data") > 0 || rs.resumed)) {
            const chunk = readableBufferShift(stream, rs);
            if (chunk === null) {
                emitReadableEnd(stream, rs);
                return;
            }
            if (stream.listenerCount("data") > 0) {
                stream.emit("data", consumeReadableChunk(rs, chunk));
            } else {
                consumeReadableChunk(rs, chunk, false);
            }
        }
        if (rs.flowing === true && rs.ended && readableBufferCount(rs) === 0 && !rs.endEmitted) {
            emitReadableEnd(stream, rs);
        }
    }

    function triggerRead(stream, rs) {
        if (rs.reading || rs.ended || rs.destroyed) return;
        rs.reading = true;
        try {
            stream._read(rs.highWaterMark);
        } finally {
            rs.reading = false;
        }
    }

    class ReadableImpl extends Stream {
        constructor(options) {
            super();
            initReadableState(this, options);
        }

        get readable() {
            const rs = this[kReadableState];
            return !rs.destroyed && !rs.endEmitted;
        }
        get readableEnded() {
            return this[kReadableState].endEmitted;
        }
        get readableFlowing() {
            return this[kReadableState].flowing;
        }
        get readableHighWaterMark() {
            return this[kReadableState].highWaterMark;
        }
        get readableObjectMode() {
            return this[kReadableState].objectMode;
        }
        get readableLength() {
            return this[kReadableState].bufferLength;
        }
        get destroyed() {
            return this[kReadableState].destroyed;
        }
        get errored() {
            return this[kReadableState].errored;
        }
        get closed() {
            return this[kReadableState].closed || Boolean(ownOpt(this, "_closeEmitted"));
        }

        _read(_size) {}

        setEncoding(encoding) {
            this[kReadableState].encoding = normalizeEncoding(encoding);
            return this;
        }

        push(chunk, encoding) {
            const rs = this[kReadableState];
            if (rs.destroyed) return false;
            if (chunk === null) {
                if (!rs.ended) {
                    rs.ended = true;
                    // Node 26.14 emits `end` on empty EOF while flowing, and also when a
                    // `readable` listener is present (after that listener returns). Paused
                    // mode and `flowing === null` with no `readable` listener wait for
                    // `read()` or `resume()`. Unread bytes still drain first.
                    if (readableBufferCount(rs) === 0) {
                        if (rs.flowing === true) {
                            // Next tick, so listeners attached after end()/push(null)
                            // still observe `end`. Destroy below does not wait for that.
                            scheduleMicrotask(() => {
                                if (rs.endEmitted || rs.destroyed) return;
                                emitReadableEnd(this, rs);
                            });
                        } else {
                            // Count listeners in the microtask so one attached after
                            // push(null) but before this turn yields still counts.
                            // `end` is synchronous after `readable` returns: an `await`
                            // on `readable` must already see `ends === 1`. A later
                            // microtask would lose that race. No listener must not emit
                            // `end` here — net.js auto-reads `flowing === null`.
                            scheduleMicrotask(() => {
                                if (rs.endEmitted || rs.destroyed) return;
                                const hadReadable = this.listenerCount("readable") > 0;
                                if (!hadReadable) return;
                                this.emit("readable");
                                if (!rs.endEmitted && !rs.destroyed && readableBufferCount(rs) === 0) {
                                    emitReadableEnd(this, rs);
                                }
                            });
                        }
                    } else if (rs.flowing === true) {
                        scheduleMicrotask(() => drainReadable(this, rs));
                    } else {
                        scheduleMicrotask(() => this.emit("readable"));
                    }
                }
                return false;
            }
            let item = chunk;
            if (!rs.objectMode) {
                if (typeof item === "string") {
                    item = Buffer.from(item, encoding || "utf8");
                } else if (item instanceof makeUint8Array) {
                    item = toBuffer(item);
                }
                if (rs.consume === null && rs.encoding !== null && item instanceof Buffer) {
                    item = item.toString(rs.encoding);
                }
            }
            if (rs.flowing === true && readableBufferCount(rs) === 0 && (this.listenerCount("data") > 0 || rs.resumed)) {
                if (this.listenerCount("data") > 0) {
                    this.emit("data", consumeReadableChunk(rs, item));
                } else {
                    consumeReadableChunk(rs, item, false);
                }
                const canMore = this.readableLength < rs.highWaterMark;
                if (canMore && rs.flowing === true && !rs.reading && !rs.ended && !rs.destroyed && !rs.pullScheduled) {
                    rs.pullScheduled = true;
                    scheduleMicrotask(() => {
                        rs.pullScheduled = false;
                        if (rs.flowing === true && !rs.reading && !rs.ended && !rs.destroyed && this.readableLength < rs.highWaterMark) {
                            triggerRead(this, rs);
                        }
                    });
                }
                return canMore;
            }
            readableBufferPush(rs, item);
            if (rs.flowing !== true) {
                scheduleMicrotask(() => {
                    if (!rs.destroyed && readableBufferCount(rs) > 0) {
                        this.emit("readable");
                    }
                });
            }
            return this.readableLength < rs.highWaterMark;
        }

        unshift(chunk, encoding) {
            const rs = this[kReadableState];
            if (chunk === null) return;
            let item = chunk;
            if (!rs.objectMode && typeof item === "string") {
                item = Buffer.from(item, encoding || "utf8");
            }
            readableBufferUnshift(rs, item);
        }

        read(size) {
            const rs = this[kReadableState];
            if (rs.destroyed) return null;
            if (readableBufferCount(rs) === 0 && !rs.ended) {
                triggerRead(this, rs);
            }
            if (readableBufferCount(rs) === 0) {
                if (rs.ended && !rs.endEmitted) {
                    emitReadableEnd(this, rs);
                }
                return null;
            }
            if (rs.objectMode || size === undefined || (rs.consume !== null && rs.encoding !== null)) {
                const out = readableBufferShift(this, rs);
                if (readableBufferCount(rs) === 0 && rs.ended && !rs.endEmitted) {
                    scheduleMicrotask(() => emitReadableEnd(this, rs));
                }
                return out === undefined ? null : consumeReadableChunk(rs, out);
            }
            const first = readableBufferPeek(rs);
            if (typeof first === "string" || !(first instanceof makeUint8Array) || first.length <= size) {
                readableBufferShift(this, rs);
                if (readableBufferCount(rs) === 0 && rs.ended && !rs.endEmitted) {
                    scheduleMicrotask(() => emitReadableEnd(this, rs));
                }
                return consumeReadableChunk(rs, first);
            }
            const part = first.subarray(0, size);
            const remainingPart = first.subarray(size);
            const oldSize = queueChunkSize(rs, first);
            rs.buffer[rs.bufferHead] = remainingPart;
            rs.bufferLength -= oldSize - queueChunkSize(rs, remainingPart);
            if (rs.bufferLength < 0) rs.bufferLength = 0;
            notifyReadableSpace(this, rs);
            return consumeReadableChunk(rs, part);
        }

        pause() {
            const rs = this[kReadableState];
            rs.resumed = false;
            if (rs.flowing !== false) {
                rs.flowing = false;
                rs.paused = true;
                this.emit("pause");
            }
            return this;
        }

        _startFlowing(fromResume) {
            const rs = this[kReadableState];
            if (fromResume) rs.resumed = true;
            if (rs.flowing !== true) {
                rs.flowing = true;
                rs.paused = false;
                if (fromResume) this.emit("resume");
                if (rs.ended && readableBufferCount(rs) === 0 && !rs.endEmitted) {
                    emitReadableEnd(this, rs);
                    return;
                }
                scheduleMicrotask(() => {
                    drainReadable(this, rs);
                    if (!rs.ended && !rs.destroyed) {
                        triggerRead(this, rs);
                        drainReadable(this, rs);
                    }
                });
            } else if (rs.ended && readableBufferCount(rs) === 0 && !rs.endEmitted) {
                emitReadableEnd(this, rs);
            } else if (readableBufferCount(rs) > 0 && (this.listenerCount("data") > 0 || rs.resumed)) {
                scheduleMicrotask(() => {
                    drainReadable(this, rs);
                });
            }
        }

        resume() {
            this._startFlowing(true);
            return this;
        }

        isPaused() {
            const rs = this[kReadableState];
            return rs.flowing === false || rs.paused;
        }

        on(eventName, listener) {
            super.on(eventName, listener);
            if (eventName === "data") {
                this._startFlowing(false);
            } else if (eventName === "readable") {
                const rs = this[kReadableState];
                if (rs.flowing === null) rs.flowing = false;
                scheduleMicrotask(() => {
                    if (!rs.ended && !rs.destroyed && readableBufferCount(rs) === 0) {
                        triggerRead(this, rs);
                    }
                });
            }
            return this;
        }

        addListener(eventName, listener) {
            return this.on(eventName, listener);
        }

        unpipe(destination) {
            const rs = this[kReadableState];
            const pipes = rs && rs.pipes;
            if (!pipes || pipes.length === 0) return this;
            if (destination === undefined) {
                const all = pipes.splice(0);
                for (let i = 0; i < all.length; i++) {
                    all[i].cleanup();
                    if (typeof all[i].dest.emit === "function") {
                        all[i].dest.emit("unpipe", this);
                    }
                }
                if (this.listenerCount("data") === 0) {
                    this.pause();
                }
                return this;
            }
            for (let i = pipes.length - 1; i >= 0; i--) {
                if (pipes[i].dest === destination) {
                    const [entry] = pipes.splice(i, 1);
                    entry.cleanup();
                    if (typeof destination.emit === "function") {
                        destination.emit("unpipe", this);
                    }
                }
            }
            if (this.listenerCount("data") === 0) {
                this.pause();
            }
            return this;
        }

        destroy(error) {
            return destroyStreamCommon(this, error, this._destroy);
        }

        async *[Symbol.asyncIterator]() {
            const rs = this[kReadableState];
            if (rs.errored) throw rs.errored;
            const pending = [];
            let pendingHead = 0;
            const pendingPush = (item) => {
                pending.push(item);
            };
            const pendingShift = () => {
                if (pendingHead >= pending.length) return undefined;
                const item = pending[pendingHead];
                pending[pendingHead] = undefined;
                pendingHead += 1;
                if (pendingHead === pending.length) {
                    pending.length = 0;
                    pendingHead = 0;
                } else if (pendingHead > 64 && pendingHead * 2 >= pending.length) {
                    pending.splice(0, pendingHead);
                    pendingHead = 0;
                }
                return item;
            };
            let ended = Boolean(rs.endEmitted || rs.destroyed);
            let failure = null;
            let waiter = null;

            while (readableBufferCount(rs) > 0) {
                const chunk = readableBufferShift(this, rs);
                if (chunk === null) {
                    ended = true;
                    break;
                }
                pendingPush(chunk);
            }
            if (pendingHead >= pending.length && !ended && rs.ended && readableBufferCount(rs) === 0) {
                emitReadableEnd(this, rs);
                ended = true;
            }

            const wake = () => {
                if (waiter !== null) {
                    const resolve = waiter;
                    waiter = null;
                    resolve();
                }
            };
            const onData = (chunk) => {
                pendingPush(chunk);
                wake();
            };
            const onEnd = () => {
                ended = true;
                wake();
            };
            const onClose = () => {
                ended = true;
                wake();
            };
            const onError = (err) => {
                failure = err || new makeError("Stream error");
                wake();
            };
            const cleanup = () => {
                this.removeListener("data", onData);
                this.removeListener("end", onEnd);
                this.removeListener("close", onClose);
                this.removeListener("error", onError);
                if (!rs.destroyed && !rs.endEmitted) {
                    if (rs.autoDestroy) this.destroy();
                    else if (this.listenerCount("data") === 0) this.pause();
                }
            };

            if (!ended) {
                this.on("end", onEnd);
                this.on("close", onClose);
                this.on("error", onError);
                this.on("data", onData);
            }
            try {
                while (true) {
                    if (pendingHead < pending.length) {
                        yield pendingShift();
                        continue;
                    }
                    if (failure !== null) {
                        throw failure;
                    }
                    if (ended || rs.endEmitted || rs.destroyed) {
                        return;
                    }
                    if (rs.errored) {
                        throw rs.errored;
                    }
                    await new Promise((resolve) => {
                        waiter = resolve;
                    });
                }
            } finally {
                cleanup();
            }
        }

        static from(iterable, options) {
            const opts = { objectMode: true, ...(options && typeof options === "object" ? options : {}) };
            const iter = typeof iterable[Symbol.asyncIterator] === "function"
                ? iterable[Symbol.asyncIterator]()
                : iterable[Symbol.iterator]();
            let reading = false;
            const r = new Readable({
                ...opts,
                read() {
                    if (reading) return;
                    reading = true;
                    bootPromiseResolve()
                        .then(() => iter.next())
                        .then(
                            (res) => {
                                reading = false;
                                if (res.done) r.push(null);
                                else if (r.push(res.value)) r._read(0);
                            },
                            (err) => {
                                reading = false;
                                r.destroy(err);
                            },
                        );
                },
            });
            return r;
        }

        static toWeb(streamReadable) {
            const iter = streamReadable[Symbol.asyncIterator]();
            return new ReadableStream({
                async pull(controller) {
                    const { value, done } = await iter.next();
                    if (done) controller.close();
                    else controller.enqueue(value);
                },
                cancel() {
                    streamReadable.destroy();
                },
            });
        }

        static fromWeb(readableStream, options) {
            const reader = readableStream.getReader();
            const r = new Readable({
                ...(options && typeof options === "object" ? options : {}),
                read() {
                    reader.read().then(
                        ({ value, done }) => {
                            if (done) r.push(null);
                            else r.push(value);
                        },
                        (err) => r.destroy(err),
                    );
                },
                destroy(err, cb) {
                    reader.cancel(err).then(() => cb(err), (e) => cb(e));
                },
            });
            return r;
        }
    }

    const Readable = installLegacyCallable("Readable", ReadableImpl, (self, args) => {
        Stream.call(self);
        initReadableState(self, args[0]);
    });

    function initWritableState(stream, options, skipSignal = false) {
        const opts = options && typeof options === "object" ? options : {};
        const objectMode = Boolean(opts.objectMode || opts.writableObjectMode);
        stream._writableState = {
            objectMode,
            highWaterMark:
                opts.writableHighWaterMark
                ?? opts.highWaterMark
                ?? (objectMode ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes),
            decodeStrings: opts.decodeStrings !== false,
            defaultEncoding: opts.defaultEncoding || "utf8",
            emitClose: opts.emitClose !== false,
            autoDestroy: opts.autoDestroy !== false,
            ended: false,
            ending: false,
            finished: false,
            corked: 0,
            writing: false,
            processing: false,
            queue: [],
            queueHead: 0,
            queueLength: 0,
            finishCallbacks: [],
            destroyed: false,
            closed: false,
            errored: null,
        };
        if (typeof opts.write === "function") {
            stream._write = opts.write;
        }
        if (typeof opts.writev === "function") {
            stream._writev = opts.writev;
        }
        if (typeof opts.final === "function") {
            stream._final = opts.final;
        }
        if (typeof opts.destroy === "function") {
            stream._destroy = opts.destroy;
        }
        if (opts.signal) {
            addAbortSignal(opts.signal, stream);
        }
    }

    function processWritableQueue(stream) {
        const ws = stream._writableState;
        if (ws.processing || ws.writing || ws.corked > 0 || ws.destroyed) return;
        ws.processing = true;
        try {
            while (!ws.destroyed) {
                if (ws.writing || ws.corked > 0) return;
                if (writableQueueCount(ws) === 0) {
                    if (ws.ending && !ws.finished) {
                        ws.writing = true;
                        let finishCalled = false;
                        const finishNow = (err) => {
                            if (finishCalled) return;
                            finishCalled = true;
                            ws.writing = false;
                            if (err) {
                                stream.destroy(err);
                                return;
                            }
                            if (!ws.destroyed && !ws.finished) {
                                ws.finished = true;
                                stream.emit("finish");
                                while (ws.finishCallbacks.length > 0) {
                                    ws.finishCallbacks.shift()();
                                }
                                const rs = ownOpt(stream, kReadableState) || stream[kReadableState];
                                if (rs && hasOwn(stream, kReadableState)) maybeDestroyAfterShutdown(stream, rs);
                                else if (ws.autoDestroy && !ws.destroyed) stream.destroy();
                            }
                        };
                        if (typeof stream._final === "function") {
                            try {
                                stream._final(finishNow);
                            } catch (err) {
                                finishNow(err);
                            }
                        } else {
                            finishNow();
                        }
                    }
                    return;
                }

                const entry = writableQueueShift(ws);
                ws.writing = true;
                let called = false;
                let failed = false;
                const onWriteComplete = (err) => {
                    if (called) return;
                    called = true;
                    ws.writing = false;
                    try {
                        if (entry.callback) entry.callback(err || null);
                    } finally {
                        releaseWritableChunk(ws, entry.chunk);
                    }
                    if (err) {
                        failed = true;
                        stream.destroy(err);
                        return;
                    }
                    if (writableQueueCount(ws) === 0 && !ws.ending) {
                        stream.emit("drain");
                    }
                    if (!ws.processing) {
                        processWritableQueue(stream);
                    }
                };
                try {
                    stream._write(entry.chunk, entry.encoding, onWriteComplete);
                } catch (err) {
                    onWriteComplete(err);
                }
                if (!called || failed) return;
                // Synchronous completion: continue the pump iteratively without
                // growing the native call stack.
            }
        } finally {
            ws.processing = false;
        }
    }

    class WritableImpl extends Stream {
        constructor(options) {
            super();
            initWritableState(this, options);
        }

        get writable() {
            const ws = this._writableState;
            return !ws.destroyed && !ws.ended && !ws.ending;
        }
        get writableEnded() {
            return this._writableState.ended;
        }
        get writableFinished() {
            return this._writableState.finished;
        }
        get writableHighWaterMark() {
            return this._writableState.highWaterMark;
        }
        get writableObjectMode() {
            return this._writableState.objectMode;
        }
        get writableLength() {
            return this._writableState.queueLength;
        }
        get writableCorked() {
            return this._writableState.corked;
        }
        get destroyed() {
            return this._writableState.destroyed;
        }
        get errored() {
            return this._writableState.errored;
        }
        get closed() {
            return this._writableState.closed || Boolean(ownOpt(this, "_closeEmitted"));
        }

        _write(_chunk, _encoding, callback) {
            callback();
        }

        setDefaultEncoding(encoding) {
            this._writableState.defaultEncoding = normalizeEncoding(encoding);
            return this;
        }

        write(chunk, encodingOrCb, maybeCb) {
            const ws = this._writableState;
            let enc = ws.defaultEncoding;
            let cb = null;
            if (typeof encodingOrCb === "function") {
                cb = encodingOrCb;
            } else {
                if (encodingOrCb !== undefined && encodingOrCb !== null) enc = encodingOrCb;
                if (typeof maybeCb === "function") cb = maybeCb;
            }
            if (ws.ended) {
                const err = makeNodeError(makeError, "ERR_STREAM_WRITE_AFTER_END", "write after end");
                if (cb) scheduleMicrotask(() => cb(err));
                this.emit("error", err);
                return false;
            }
            let item = chunk;
            if (!ws.objectMode && ws.decodeStrings && typeof item === "string") {
                item = Buffer.from(item, enc);
                enc = "buffer";
            }
            writableQueuePush(ws, { chunk: item, encoding: enc, callback: cb });
            processWritableQueue(this);
            return ws.queueLength < ws.highWaterMark;
        }

        end(chunkOrCb, encodingOrCb, maybeCb) {
            const ws = this._writableState;
            let chunk;
            let enc = ws.defaultEncoding;
            let cb = null;
            if (typeof chunkOrCb === "function") {
                cb = chunkOrCb;
            } else {
                chunk = chunkOrCb;
                if (typeof encodingOrCb === "function") {
                    cb = encodingOrCb;
                } else {
                    if (encodingOrCb !== undefined) enc = encodingOrCb;
                    if (typeof maybeCb === "function") cb = maybeCb;
                }
            }
            if (!ws.ended) {
                if (chunk !== undefined && chunk !== null) {
                    this.write(chunk, enc);
                }
                ws.ended = true;
                ws.ending = true;
                if (cb) ws.finishCallbacks.push(cb);
                processWritableQueue(this);
            } else if (cb) {
                if (ws.finished) scheduleMicrotask(cb);
                else ws.finishCallbacks.push(cb);
            }
            return this;
        }

        cork() {
            this._writableState.corked += 1;
        }

        uncork() {
            const ws = this._writableState;
            if (ws.corked > 0) {
                ws.corked -= 1;
                if (ws.corked === 0) processWritableQueue(this);
            }
        }

        destroy(error) {
            return destroyStreamCommon(this, error, this._destroy);
        }

        static toWeb(streamWritable) {
            return new WritableStream({
                write(chunk) {
                    return new Promise((resolve, reject) => {
                        streamWritable.write(chunk, (err) => {
                            if (err) reject(err);
                            else resolve();
                        });
                    });
                },
                close() {
                    return new Promise((resolve, reject) => {
                        streamWritable.once("error", reject);
                        streamWritable.end(resolve);
                    });
                },
                abort(reason) {
                    streamWritable.destroy(reason instanceof Error ? reason : new makeError(String(reason)));
                },
            });
        }

        static fromWeb(writableStream, options) {
            const writer = writableStream.getWriter();
            return new Writable({
                ...(options && typeof options === "object" ? options : {}),
                write(chunk, _enc, cb) {
                    writer.write(chunk).then(() => cb(), cb);
                },
                final(cb) {
                    writer.close().then(() => cb(), cb);
                },
                destroy(err, cb) {
                    writer.abort(err).then(() => cb(err), (e) => cb(e));
                },
            });
        }
    }

    const Writable = installLegacyCallable("Writable", WritableImpl, (self, args) => {
        Stream.call(self);
        initWritableState(self, args[0]);
    });

    class DuplexImpl extends Readable {
        constructor(options) {
            super(options);
            const opts = options && typeof options === "object" ? options : {};
            this.allowHalfOpen = opts.allowHalfOpen !== false;
            initWritableState(this, opts, true);
        }

        get writable() { return !this._writableState.destroyed && !this._writableState.ended && !this._writableState.ending; }
        get writableEnded() { return this._writableState.ended; }
        get writableFinished() { return this._writableState.finished; }
        get writableHighWaterMark() { return this._writableState.highWaterMark; }
        get writableObjectMode() { return this._writableState.objectMode; }
        get writableCorked() { return this._writableState.corked; }
        get closed() {
            return this[kReadableState].closed || this._writableState.closed || Boolean(ownOpt(this, "_closeEmitted"));
        }

        _write(chunk, encoding, callback) { callback(); }
        setDefaultEncoding(encoding) { return Writable.prototype.setDefaultEncoding.call(this, encoding); }
        write(chunk, encodingOrCb, maybeCb) { return Writable.prototype.write.call(this, chunk, encodingOrCb, maybeCb); }
        end(chunkOrCb, encodingOrCb, maybeCb) { return Writable.prototype.end.call(this, chunkOrCb, encodingOrCb, maybeCb); }
        cork() { return Writable.prototype.cork.call(this); }
        uncork() { return Writable.prototype.uncork.call(this); }

        static from(src) {
            if (src instanceof Duplex) return src;
            if (typeof src === "string" || src instanceof makeUint8Array) {
                const d = new PassThrough();
                d.end(src);
                return d;
            }
            if (src && typeof src === "object" && (typeof src[Symbol.asyncIterator] === "function" || typeof src[Symbol.iterator] === "function")) {
                return Readable.from(src);
            }
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Duplex.from requires a stream, string, Buffer, or iterable");
        }

        static toWeb(streamDuplex) {
            return {
                readable: Readable.toWeb(streamDuplex),
                writable: Writable.toWeb(streamDuplex),
            };
        }

        static fromWeb(pair, options) {
            const reader = pair.readable.getReader();
            const writer = pair.writable.getWriter();
            const d = new Duplex({
                ...(options && typeof options === "object" ? options : {}),
                read() {
                    reader.read().then(
                        ({ value, done }) => {
                            if (done) d.push(null);
                            else d.push(value);
                        },
                        (err) => d.destroy(err),
                    );
                },
                write(chunk, _enc, cb) {
                    writer.write(chunk).then(() => cb(), cb);
                },
                final(cb) {
                    writer.close().then(() => cb(), cb);
                },
            });
            return d;
        }
    }

    const Duplex = installLegacyCallable("Duplex", DuplexImpl, (self, args) => {
        const options = args[0];
        Readable.call(self, options);
        const opts = options && typeof options === "object" ? options : {};
        self.allowHalfOpen = opts.allowHalfOpen !== false;
        initWritableState(self, opts, true);
    });

    // Copy writableLength getter cleanly onto Duplex.prototype.
    objectDefineProperty(
        Duplex.prototype,
        "writableLength",
        getOwnPropertyDescriptor(Writable.prototype, "writableLength"),
    );

    function initTransformHooks(stream, options) {
        const opts = options && typeof options === "object" ? options : {};
        if (typeof opts.transform === "function") {
            stream._transform = opts.transform;
        }
        if (typeof opts.flush === "function") {
            stream._flush = opts.flush;
        }
        const rs = stream[kReadableState];
        let pendingWriteCallback = null;
        function releasePendingWrite() {
            if (pendingWriteCallback === null) return;
            const cb = pendingWriteCallback;
            pendingWriteCallback = null;
            cb();
        }
        rs.onBufferDrained = () => {
            if (pendingWriteCallback !== null && stream.readableLength < rs.highWaterMark) {
                releasePendingWrite();
            }
        };
        const previousRead = stream._read;
        stream._read = function (size) {
            if (pendingWriteCallback !== null) {
                releasePendingWrite();
                return;
            }
            if (
                typeof previousRead === "function" &&
                previousRead !== ReadableImpl.prototype._read
            ) {
                return previousRead.call(this, size);
            }
        };
        stream._write = (chunk, encoding, callback) => {
            let called = false;
            const afterTransform = (err, data) => {
                if (called) {
                    const multiErr = makeNodeError(makeError, "ERR_MULTIPLE_CALLBACK", "Callback called multiple times");
                    stream.emit("error", multiErr);
                    return;
                }
                called = true;
                if (err) {
                    callback(err);
                    return;
                }
                if (data !== undefined) {
                    const canContinue = stream.push(data);
                    if (canContinue === false && !rs.destroyed) {
                        pendingWriteCallback = () => callback(null);
                        return;
                    }
                }
                callback(null);
            };
            stream._transform(chunk, encoding, afterTransform);
        };
        stream._final = (callback) => {
            let called = false;
            const afterFlush = (err, data) => {
                if (called) {
                    const multiErr = makeNodeError(makeError, "ERR_MULTIPLE_CALLBACK", "Callback called multiple times");
                    stream.emit("error", multiErr);
                    return;
                }
                called = true;
                if (data !== undefined) stream.push(data);
                if (!err) stream.push(null);
                callback(err);
            };
            if (typeof stream._flush === "function") {
                stream._flush(afterFlush);
            } else {
                afterFlush();
            }
        };
    }

    class TransformImpl extends Duplex {
        constructor(options) {
            super(options);
            initTransformHooks(this, options);
        }

        _transform(chunk, _encoding, callback) {
            callback(null, chunk);
        }
    }

    const Transform = installLegacyCallable("Transform", TransformImpl, (self, args) => {
        Duplex.call(self, args[0]);
        initTransformHooks(self, args[0]);
    });

    class PassThrough extends Transform {}

    function isErroredFn(stream) {
        return Boolean(stream && stream.errored);
    }

    function isReadableNodeStream(stream) {
        return Boolean(
            stream
            && typeof stream === "object"
            && (stream[kReadableState]
                || stream.readable === true
                || typeof stream.read === "function"),
        );
    }

    function isWritableNodeStream(stream) {
        return Boolean(
            stream
            && typeof stream === "object"
            && (ownOpt(stream, "_writableState")
                || stream.writable === true
                || (typeof stream.write === "function" && typeof stream.end === "function")),
        );
    }

    function isReadableFn(stream) {
        if (!stream || typeof stream !== "object") return false;
        if (stream.destroyed || stream.errored) return false;
        if (typeof stream.readable === "boolean") return stream.readable;
        return typeof stream.read === "function";
    }

    function isWritableFn(stream) {
        if (!stream || typeof stream !== "object") return false;
        if (stream.destroyed || stream.errored) return false;
        if (typeof stream.writable === "boolean") return stream.writable;
        return typeof stream.write === "function" && typeof stream.end === "function";
    }

    function addAbortSignal(signal, stream) {
        if (!signal || typeof signal !== "object" || typeof signal.addEventListener !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal must be an AbortSignal");
        }
        const onAbort = () => {
            const err = signal.reason !== undefined
                ? signal.reason
                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
            if (typeof stream.destroy === "function") stream.destroy(err);
        };
        if (signal.aborted) {
            onAbort();
            return stream;
        }
        const sub = addAbortListener(signal, onAbort);
        if (typeof stream.once === "function") {
            stream.once("close", () => sub[Symbol.dispose]());
        }
        return stream;
    }

    function finishedFn(stream, optsOrCb, maybeCb) {
        let opts = {};
        let callback = optsOrCb;
        if (typeof maybeCb === "function") {
            opts = optsOrCb && typeof optsOrCb === "object" ? optsOrCb : {};
            callback = maybeCb;
        }
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        let done = false;
        let abortSub = null;
        const finish = (err) => {
            if (done) return;
            done = true;
            if (abortSub) abortSub[Symbol.dispose]();
            if (typeof stream.removeListener === "function") {
                stream.removeListener("end", onEnd);
                stream.removeListener("finish", onFinish);
                stream.removeListener("error", onError);
                stream.removeListener("close", onClose);
            }
            callback(err);
        };
        const optReadable = ownOpt(opts, "readable");
        const optWritable = ownOpt(opts, "writable");
        const optError = ownOpt(opts, "error");
        const optSignal = ownOpt(opts, "signal");
        const isR = optReadable !== false && isReadableNodeStream(stream);
        const isW = optWritable !== false && isWritableNodeStream(stream);
        let rDone = !isR || Boolean(stream.readableEnded);
        let wDone = !isW || Boolean(stream.writableFinished);
        const rsState = stream[kReadableState];
        const wsState = ownOpt(stream, "_writableState");
        const hasState = Boolean(rsState || wsState);
        const emitClose = hasState && Boolean(
            (rsState && rsState.emitClose !== false) || (wsState && wsState.emitClose !== false),
        );
        const autoDestroy = (!rsState || rsState.autoDestroy !== false)
            && (!wsState || wsState.autoDestroy !== false);
        const willEmitClose = emitClose && (
            Boolean(stream.destroyed)
            || (autoDestroy
                && (!rsState || isR || rsState.endEmitted)
                && (!wsState || isW || wsState.finished))
        );
        const isClosed = Boolean(stream.closed || ownOpt(stream, "_closeEmitted"));
        let cDone = !willEmitClose || isClosed;
        const onEnd = () => {
            rDone = true;
            if (wDone && cDone) finish();
        };
        const onFinish = () => {
            wDone = true;
            if (rDone && cDone) finish();
        };
        const onError = (err) => finish(err || new makeError("Stream error"));
        const onClose = () => {
            cDone = true;
            if ((!rDone || !wDone) && !stream.errored) {
                finish(makeNodeError(makeError, "ERR_STREAM_PREMATURE_CLOSE", "Premature close"));
            } else {
                finish(optError !== false ? (stream.errored || undefined) : undefined);
            }
        };
        if (typeof stream.on === "function") {
            if (isR) stream.on("end", onEnd);
            if (isW) stream.on("finish", onFinish);
            if (optError !== false) stream.on("error", onError);
            stream.on("close", onClose);
        }
        if (optSignal) {
            abortSub = addAbortListener(optSignal, () => {
                finish(optSignal.reason !== undefined ? optSignal.reason : makeNodeError(makeError, "ABORT_ERR", "Aborted"));
            });
        }
        if (optError !== false && stream.errored) {
            scheduleMicrotask(() => finish(stream.errored));
        } else if ((isClosed || (stream.destroyed && !willEmitClose)) && (!rDone || !wDone) && !stream.errored) {
            scheduleMicrotask(() => finish(makeNodeError(makeError, "ERR_STREAM_PREMATURE_CLOSE", "Premature close")));
        } else if ((rDone && wDone && cDone) || ((isClosed || (stream.destroyed && !willEmitClose)) && stream.errored)) {
            scheduleMicrotask(() => finish());
        }
        return () => finish();
    }

    function pipelineFn(...args) {
        let streams = args;
        let callback = null;
        if (typeof args[args.length - 1] === "function") {
            callback = args[args.length - 1];
            streams = args.slice(0, -1);
        }
        if (streams.length === 1 && arrayIsArray(streams[0])) {
            streams = streams[0];
        }
        if (streams.length < 2) {
            const err = makeNodeError(makeTypeError, "ERR_MISSING_ARGS", "pipeline requires at least 2 streams");
            if (callback) {
                scheduleMicrotask(() => callback(err));
                return streams[0];
            }
            throw err;
        }
        let finishedAll = false;
        const done = (err) => {
            if (finishedAll) return;
            finishedAll = true;
            if (err) {
                for (let i = 0; i < streams.length; i++) {
                    if (streams[i] && typeof streams[i].destroy === "function" && !streams[i].destroyed) {
                        streams[i].destroy(err);
                    }
                }
            }
            if (callback) callback(err);
        };
        for (let i = 0; i < streams.length; i++) {
            const s = streams[i];
            if (s && typeof s.on === "function") {
                s.on("error", (err) => done(err));
            }
            if (i < streams.length - 1) {
                s.pipe(streams[i + 1]);
            }
        }
        const lastIndex = streams.length - 1;
        let completedStages = 0;
        for (let i = 0; i < streams.length; i++) {
            const s = streams[i];
            const stageOpts = {
                __proto__: null,
                readable: i < lastIndex,
                writable: i > 0,
                error: true,
            };
            finishedFn(s, stageOpts, (err) => {
                if (finishedAll) return;
                if (err) {
                    done(err);
                    return;
                }
                completedStages += 1;
                if (completedStages === streams.length) done();
            });
        }
        return streams[lastIndex];
    }

    function composeFn(...streams) {
        if (streams.length === 0) {
            throw makeNodeError(makeTypeError, "ERR_MISSING_ARGS", "compose requires at least 1 stream");
        }
        if (streams.length === 1) return streams[0];
        const first = streams[0];
        const last = streams[streams.length - 1];
        for (let i = 0; i < streams.length - 1; i++) {
            streams[i].pipe(streams[i + 1]);
        }
        const composed = new Duplex({
            read() {
                if (last && typeof last.resume === "function") last.resume();
            },
            write(chunk, enc, cb) { return first.write(chunk, enc, cb); },
            final(cb) { first.end(cb); },
            destroy(err, cb) {
                if (last && typeof last.removeListener === "function") {
                    last.removeListener("data", onComposedData);
                    last.removeListener("end", onComposedEnd);
                }
                for (const s of streams) {
                    if (s && typeof s.on === "function") s.removeListener("error", onComposedError);
                    if (s && typeof s.destroy === "function") s.destroy(err);
                }
                cb(err);
            },
        });
        const onComposedData = (chunk) => {
            if (composed.push(chunk) === false && last && typeof last.pause === "function") {
                last.pause();
            }
        };
        const onComposedEnd = () => { composed.push(null); };
        const onComposedError = (err) => composed.destroy(err);
        const composedReadable = composed[kReadableState];
        composedReadable.onBufferDrained = () => {
            if (last && typeof last.resume === "function") last.resume();
        };
        last.on("data", onComposedData);
        last.on("end", onComposedEnd);
        for (const s of streams) {
            if (s && typeof s.on === "function") {
                s.on("error", onComposedError);
            }
        }
        return composed;
    }

    function promiseAbortReason(signal) {
        const reason = signal ? signal.reason : undefined;
        // finish() treats a falsy error as success. 0, "", false, null, and
        // undefined must still reject as an abort.
        if (reason) return reason;
        const err = makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
        err.name = "AbortError";
        return err;
    }

    const streamPromisesMod = Object.freeze({
        pipeline(streamsOrFirst, ...rest) {
            let stages;
            let opts;
            if (arrayIsArray(streamsOrFirst)) {
                stages = streamsOrFirst;
                opts = rest[0];
            } else {
                const last = rest[rest.length - 1];
                if (last && typeof last === "object" && typeof last.pipe !== "function" && typeof last[Symbol.asyncIterator] !== "function") {
                    opts = last;
                    stages = [streamsOrFirst, ...rest.slice(0, -1)];
                } else {
                    stages = [streamsOrFirst, ...rest];
                }
            }
            return new Promise((resolve, reject) => {
                const signal = opts && opts.signal;
                if (signal && signal.aborted) {
                    reject(promiseAbortReason(signal));
                    return;
                }
                let abortSub = null;
                const cleanupAbort = () => {
                    if (abortSub !== null) {
                        const sub = abortSub;
                        abortSub = null;
                        try {
                            if (typeof sub[Symbol.dispose] === "function") sub[Symbol.dispose]();
                        } catch {
                            // ignore disposal failures
                        }
                    }
                };
                let settled = false;
                const finish = (err) => {
                    if (settled) return;
                    settled = true;
                    cleanupAbort();
                    if (err) reject(err);
                    else resolve(undefined);
                };
                pipelineFn(...stages, finish);
                if (signal && typeof signal.addEventListener === "function") {
                    const onAbort = () => {
                        const reason = promiseAbortReason(signal);
                        for (let i = 0; i < stages.length; i++) {
                            const s = stages[i];
                            try {
                                if (s && typeof s.destroy === "function" && !s.destroyed) {
                                    s.destroy(reason);
                                }
                            } catch {
                                // A throwing destroy hook must not strand abort.
                            }
                        }
                        // Settle even when a destroy hook never calls its callback.
                        finish(reason);
                    };
                    abortSub = addAbortListener(signal, onAbort);
                }
            });
        },
        finished(stream, options) {
            return new Promise((resolve, reject) => {
                finishedFn(stream, options || {}, (err) => {
                    if (err) reject(err);
                    else resolve(undefined);
                });
            });
        },
    });

    const streamConsumersMod = (() => {
        const promiseThen = fnCallBind(Promise.prototype.then);
        const symbolAsyncIterator = Symbol.asyncIterator;
        const jsonParse = JSON.parse;
        const weakMapDelete = fnCallBind(WeakMap.prototype.delete);
        const hostBufferDecode = host.bufferDecode;
        const hostBufferEncode = host.bufferEncode;
        const MAX_CONSUMER_CHUNKS = 65536;
        const kPrivateBytes = new makeWeakMap();

        // Opaque tokens protect private backing-store views from species/thenable mutation prior to adoption;
        // same-realm confidentiality of public returned objects is out of scope for ECMAScript promises (isolate via separate Runtime / Worker realms).
        function makeByteBox(bytes) {
            const tok = objectCreate(null);
            weakMapSet(kPrivateBytes, tok, bytes);
            return tok;
        }

        function takeByteBox(tok) {
            const bytes = weakMapGet(kPrivateBytes, tok);
            weakMapDelete(kPrivateBytes, tok);
            if (bytes === undefined) {
                throw new makeTypeError("Invalid internal byte token");
            }
            return bytes;
        }

        async function collectStreamChunksBox(
            stream,
            maxBytes = MAX_TO_BYTES,
            limitMessage = "Stream consumer output exceeds maximum allowed bytes",
        ) {
            let buf = null;
            let capacity = 0;
            let total = 0;
            let chunkCount = 0;
            const iterable = stream && typeof stream.getReader === "function"
                ? stream.values()
                : stream;
            if (!iterable || typeof iterable[symbolAsyncIterator] !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "stream must be an AsyncIterable or ReadableStream");
            }

            const ensureCapacity = (needed) => {
                if (needed <= capacity) return;
                let nextCap = capacity > 0 ? capacity * 2 : 4096;
                if (nextCap < needed) nextCap = needed;
                if (maxBytes !== undefined && nextCap > maxBytes) nextCap = maxBytes;
                const nextBuf = new makeUint8Array(nextCap);
                if (buf !== null && total > 0) {
                    typedArraySet(nextBuf, new makeUint8Array(taBufferOf(buf), taByteOffsetOf(buf), total), 0);
                }
                buf = nextBuf;
                capacity = nextCap;
            };

            for await (const chunk of iterable) {
                chunkCount += 1;
                if (chunkCount > MAX_CONSUMER_CHUNKS) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        `Stream exceeded maximum chunk count (${MAX_CONSUMER_CHUNKS})`,
                    );
                }
                let bytes;
                if (typeof chunk === "string") {
                    if (chunk.length === 0) continue;
                    if (maxBytes !== undefined && chunk.length > maxBytes - total) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", limitMessage);
                    }
                    bytes = hostBufferDecode(chunk, "utf8");
                } else {
                    bytes = toBytes(chunk, "utf8");
                }
                const len = taByteLengthOf(bytes);
                if (len === 0) continue;
                if (maxBytes !== undefined && len > maxBytes - total) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", limitMessage);
                }
                ensureCapacity(total + len);
                typedArraySet(buf, bytes, total);
                total += len;
            }

            let out;
            if (buf === null || total === 0) {
                out = new makeUint8Array(0);
            } else if (capacity === total) {
                out = buf;
            } else {
                out = new makeUint8Array(total);
                typedArraySet(out, new makeUint8Array(taBufferOf(buf), taByteOffsetOf(buf), total), 0);
            }
            return makeByteBox(out);
        }

        const consumers = {
            arrayBuffer(stream) {
                return promiseThen(collectStreamChunksBox(stream), (tok) => taBufferOf(takeByteBox(tok)));
            },
            blob(stream) {
                return promiseThen(
                    collectStreamChunksBox(stream, MAX_BLOB_BYTES, "Blob size exceeds maximum allowed bytes"),
                    (tok) => createBlobFromPrivateBytes(takeByteBox(tok), ""),
                );
            },
            buffer(stream) {
                return promiseThen(collectStreamChunksBox(stream), (tok) => {
                    const u8 = takeByteBox(tok);
                    return new Buffer(taBufferOf(u8), taByteOffsetOf(u8), taByteLengthOf(u8));
                });
            },
            bytes(stream) {
                return promiseThen(collectStreamChunksBox(stream), (tok) => takeByteBox(tok));
            },
            json(stream) {
                return promiseThen(
                    collectStreamChunksBox(stream),
                    (tok) => jsonParse(hostBufferEncode(takeByteBox(tok), "utf8")),
                );
            },
            text(stream) {
                return promiseThen(
                    collectStreamChunksBox(stream),
                    (tok) => hostBufferEncode(takeByteBox(tok), "utf8"),
                );
            },
        };
        return objectFreeze(consumers);
    })();

    Stream.Stream = Stream;
    Stream.Readable = Readable;
    Stream.Writable = Writable;
    Stream.Duplex = Duplex;
    Stream.Transform = Transform;
    Stream.PassThrough = PassThrough;
    Stream.pipeline = pipelineFn;
    Stream.finished = finishedFn;
    Stream.compose = composeFn;
    Stream.addAbortSignal = addAbortSignal;
    Stream.isErrored = isErroredFn;
    Stream.isReadable = isReadableFn;
    Stream.isWritable = isWritableFn;
    Stream.getDefaultHighWaterMark = getDefaultHighWaterMark;
    Stream.setDefaultHighWaterMark = setDefaultHighWaterMark;
    Stream.promises = streamPromisesMod;
    Stream.consumers = streamConsumersMod;

    const streamMod = Stream;
