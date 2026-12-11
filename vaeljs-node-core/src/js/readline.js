    // -------------------------------------------------------------------------
    // node:readline & node:readline/promises (V8 + QuickJS)
    // -------------------------------------------------------------------------
    let readlineMod = null;
    let readlinePromisesMod = null;

    {
        // Only EventEmitter, Buffer, Stream, and `process.stdin`/`stdout` are
        // used, so both engines share this implementation.
        const keypressStreams = new WeakSet();

        function clearLineFn(stream, dir, callback) {
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            const seq = dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K";
            return stream.write(seq, callback);
        }

        function clearScreenDownFn(stream, callback) {
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            return stream.write("\x1b[0J", callback);
        }

        function cursorToFn(stream, x, y, callback) {
            let cb = callback;
            let row = y;
            if (typeof y === "function") {
                cb = y;
                row = undefined;
            }
            if (!stream || typeof stream.write !== "function") {
                if (typeof cb === "function") scheduleMicrotask(cb);
                return true;
            }
            const col = typeof x === "number" && numberIsFinite(x) ? mathTrunc(x) + 1 : 1;
            const seq = typeof row === "number" && numberIsFinite(row)
                ? `\x1b[${mathTrunc(row) + 1};${col}H`
                : `\x1b[${col}G`;
            return stream.write(seq, cb);
        }

        function moveCursorFn(stream, dx, dy, callback) {
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            let seq = "";
            if (typeof dx === "number" && numberIsFinite(dx) && dx !== 0) {
                seq += dx > 0 ? `\x1b[${mathTrunc(dx)}C` : `\x1b[${mathTrunc(-dx)}D`;
            }
            if (typeof dy === "number" && numberIsFinite(dy) && dy !== 0) {
                seq += dy > 0 ? `\x1b[${mathTrunc(dy)}B` : `\x1b[${mathTrunc(-dy)}A`;
            }
            if (seq.length > 0) {
                return stream.write(seq, callback);
            }
            if (typeof callback === "function") scheduleMicrotask(callback);
            return true;
        }

        function emitKeypressEventsFn(stream, _iface) {
            if (!stream || typeof stream.on !== "function" || keypressStreams.has(stream)) {
                return;
            }
            keypressStreams.add(stream);
            stream.on("data", (chunk) => {
                const str = typeof chunk === "string"
                    ? chunk
                    : host.bufferEncode(toBytes(chunk, "utf8"), "utf8");
                for (let i = 0; i < str.length; i++) {
                    const ch = str[i];
                    const code = ch.charCodeAt(0);
                    if (ch === "\x1b" && i + 1 < str.length && str[i + 1] === "[") {
                        const seqEnd = i + 2 < str.length ? str[i + 2] : "";
                        const map = { A: "up", B: "down", C: "right", D: "left", H: "home", F: "end" };
                        if (map[seqEnd]) {
                            const seq = str.slice(i, i + 3);
                            stream.emit("keypress", undefined, { sequence: seq, name: map[seqEnd], ctrl: false, meta: false, shift: false });
                            i += 2;
                            continue;
                        }
                    }
                    const key = {
                        sequence: ch,
                        name: ch === "\r" ? "return"
                            : ch === "\n" ? "enter"
                            : ch === "\t" ? "tab"
                            : ch === "\x7f" || ch === "\b" ? "backspace"
                            : ch === "\x1b" ? "escape"
                            : code < 27 ? stringFromCharCode(code + 96)
                            : ch.toLowerCase(),
                        ctrl: code > 0 && code < 27 && ch !== "\r" && ch !== "\n" && ch !== "\t",
                        meta: false,
                        shift: ch >= "A" && ch <= "Z",
                    };
                    stream.emit("keypress", ch, key);
                }
            });
        }

        class ReadlineInterface extends EventEmitter {
            constructor(inputOrOpts, output, completer, terminal) {
                super();
                let opts = {};
                if (inputOrOpts && typeof inputOrOpts === "object" && typeof inputOrOpts.on !== "function") {
                    opts = inputOrOpts;
                } else {
                    opts = { input: inputOrOpts, output, completer, terminal };
                }
                this.input = ownOpt(opts, "input");
                if (!this.input || typeof this.input.on !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.input must be a readable stream");
                }
                this.output = ownOpt(opts, "output") ?? null;
                this.completer = ownOpt(opts, "completer");
                this.terminal = Boolean(ownOpt(opts, "terminal") ?? (this.output && this.output.isTTY));
                this._prompt = ownOpt(opts, "prompt") !== undefined ? String(opts.prompt) : "> ";
                this.history = arrayIsArray(ownOpt(opts, "history")) ? opts.history.slice() : [];
                this.historySize = Number(ownOpt(opts, "historySize") ?? 30);
                this.removeHistoryDuplicates = Boolean(ownOpt(opts, "removeHistoryDuplicates"));
                this.line = "";
                this.cursor = 0;
                this.closed = false;
                this._paused = false;
                this._buffer = "";
                this._sawCr = false;
                this._questionQueue = [];
                this._decoder = new StringDecoder("utf8");

                this._onData = (chunk) => {
                    if (this.closed) return;
                    const text = typeof chunk === "string" ? chunk : this._decoder.write(toBytes(chunk, "utf8"));
                    this._feed(text);
                };
                this._onEnd = () => {
                    if (this.closed) return;
                    const tail = this._decoder.end();
                    if (tail) this._feed(tail);
                    if (this._buffer.length > 0) {
                        const last = this._buffer;
                        this._buffer = "";
                        this._emitLine(last);
                    }
                    this.close();
                };
                this._onError = (err) => {
                    this.emit("error", err);
                };

                this.input.on("data", this._onData);
                this.input.on("end", this._onEnd);
                this.input.on("error", this._onError);

                const signal = ownOpt(opts, "signal");
                if (signal) {
                    if (signal.aborted) {
                        scheduleMicrotask(() => this.close());
                    } else {
                        this._abortSub = addAbortListener(signal, () => this.close());
                    }
                }
            }

            _feed(text) {
                const MAX_LINE_LENGTH = 1048576;
                let start = 0;
                if (this._sawCr) {
                    this._sawCr = false;
                    if (text.length > 0 && text.charCodeAt(0) === 10) {
                        start = 1;
                    }
                }
                for (let i = start; i < text.length; i++) {
                    const code = text.charCodeAt(i);
                    if (code === 13 || code === 10) {
                        const seg = text.slice(start, i);
                        if (this._buffer.length + seg.length > MAX_LINE_LENGTH) {
                            this._buffer = "";
                            this.close();
                            this.emit(
                                "error",
                                makeNodeError(
                                    makeRangeError,
                                    "ERR_OUT_OF_RANGE",
                                    "readline line exceeded maximum length of 1048576 characters",
                                ),
                            );
                            return;
                        }
                        const line = this._buffer.length > 0 ? this._buffer + seg : seg;
                        this._buffer = "";
                        if (code === 13) {
                            if (i + 1 < text.length && text.charCodeAt(i + 1) === 10) {
                                i++;
                            } else {
                                this._sawCr = true;
                            }
                        }
                        start = i + 1;
                        this._emitLine(line);
                        if (this.closed) return;
                    }
                }
                if (start < text.length) {
                    const rem = text.slice(start);
                    if (this._buffer.length + rem.length > MAX_LINE_LENGTH) {
                        this._buffer = "";
                        this.close();
                        this.emit(
                            "error",
                            makeNodeError(
                                makeRangeError,
                                "ERR_OUT_OF_RANGE",
                                "readline line exceeded maximum length of 1048576 characters",
                            ),
                        );
                        return;
                    }
                    this._buffer += rem;
                }
                this.line = this._buffer;
                this.cursor = this._buffer.length;
            }

            _emitLine(line) {
                if (this.historySize > 0 && line.length > 0) {
                    if (this.removeHistoryDuplicates) {
                        const existing = this.history.indexOf(line);
                        if (existing !== -1) this.history.splice(existing, 1);
                    }
                    this.history.unshift(line);
                    if (this.history.length > this.historySize) {
                        this.history.length = this.historySize;
                    }
                    this.emit("history", this.history);
                }
                if (this._questionQueue.length > 0) {
                    const entry = this._questionQueue.shift();
                    entry.resolve(line);
                } else {
                    this.emit("line", line);
                }
            }

            setPrompt(prompt) {
                this._prompt = String(prompt);
            }

            getPrompt() {
                return this._prompt;
            }

            prompt(preserveCursor) {
                if (this.closed) return;
                if (this._paused) this.resume();
                if (this.output && typeof this.output.write === "function") {
                    this.output.write(this._prompt);
                }
                if (!preserveCursor) {
                    this.cursor = 0;
                }
            }

            question(query, optionsOrCb, maybeCb) {
                let opts = {};
                let cb = maybeCb;
                if (typeof optionsOrCb === "function") {
                    cb = optionsOrCb;
                } else if (optionsOrCb && typeof optionsOrCb === "object") {
                    opts = optionsOrCb;
                }
                if (this.output && typeof this.output.write === "function" && query) {
                    this.output.write(String(query));
                }
                const signal = ownOpt(opts, "signal");
                if (signal && signal.aborted) {
                    return;
                }
                let settled = false;
                let abortSub = null;
                const entry = {
                    resolve: (answer) => {
                        if (settled) return;
                        settled = true;
                        if (abortSub) abortSub[Symbol.dispose]();
                        if (typeof cb === "function") cb(answer);
                    },
                    abort: () => {
                        if (settled) return;
                        settled = true;
                        if (abortSub) abortSub[Symbol.dispose]();
                    },
                };
                if (this.closed) return;
                if (signal) {
                    abortSub = addAbortListener(signal, () => {
                        settled = true;
                        const idx = this._questionQueue.indexOf(entry);
                        if (idx !== -1) this._questionQueue.splice(idx, 1);
                    });
                }
                this._questionQueue.push(entry);
            }

            write(data, _key) {
                if (this.closed) return;
                if (typeof data === "string") {
                    this._feed(data);
                }
            }

            pause() {
                if (this._paused) return this;
                this._paused = true;
                if (typeof this.input.pause === "function") this.input.pause();
                this.emit("pause");
                return this;
            }

            resume() {
                if (!this._paused) return this;
                this._paused = false;
                if (typeof this.input.resume === "function") this.input.resume();
                this.emit("resume");
                return this;
            }

            getCursorPos() {
                return { rows: 0, cols: this.cursor };
            }

            close() {
                if (this.closed) return;
                this.closed = true;
                if (this._abortSub) {
                    this._abortSub[Symbol.dispose]();
                    this._abortSub = null;
                }
                while (this._questionQueue.length > 0) {
                    const entry = this._questionQueue.shift();
                    entry.abort();
                }
                this.input.removeListener("data", this._onData);
                this.input.removeListener("end", this._onEnd);
                this.input.removeListener("error", this._onError);
                this.emit("close");
            }

            [Symbol.dispose]() {
                this.close();
            }

            async *[Symbol.asyncIterator]() {
                const queue = [];
                const HIGH_WATER = 64;
                const LOW_WATER = 16;
                let resolveNext = null;
                let closed = this.closed;

                const onLine = (line) => {
                    if (resolveNext) {
                        const r = resolveNext;
                        resolveNext = null;
                        r({ value: line, done: false });
                    } else {
                        queue.push(line);
                        if (queue.length >= HIGH_WATER && !this._paused) {
                            this.pause();
                        }
                    }
                };
                const onClose = () => {
                    closed = true;
                    if (resolveNext) {
                        const r = resolveNext;
                        resolveNext = null;
                        r({ value: undefined, done: true });
                    }
                };
                this.on("line", onLine);
                this.once("close", onClose);
                try {
                    while (true) {
                        if (queue.length > 0) {
                            const line = queue.shift();
                            if (this._paused && !this.closed && queue.length < LOW_WATER) {
                                this.resume();
                            }
                            yield line;
                            continue;
                        }
                        if (closed) break;
                        const next = await new Promise((resolve) => {
                            resolveNext = resolve;
                        });
                        if (next.done) break;
                        yield next.value;
                    }
                } finally {
                    this.removeListener("line", onLine);
                    this.removeListener("close", onClose);
                    this.close();
                }
            }
        }

        class PromisesInterface extends ReadlineInterface {
            question(query, options) {
                if (this.closed) {
                    return bootPromiseReject(
                        makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed"),
                    );
                }
                const opts = options && typeof options === "object" ? options : {};
                const signal = ownOpt(opts, "signal");
                if (signal && signal.aborted) {
                    const err = new makeError("The operation was aborted");
                    err.name = "AbortError";
                    defineDataProp(err, "code", "ABORT_ERR");
                    return bootPromiseReject(err);
                }
                return new Promise((resolve, reject) => {
                    let abortSub = null;
                    let settled = false;
                    const onClose = () => {
                        if (settled) return;
                        settled = true;
                        if (abortSub) abortSub[Symbol.dispose]();
                        reject(
                            makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed"),
                        );
                    };
                    if (signal) {
                        abortSub = addAbortListener(signal, () => {
                            if (settled) return;
                            settled = true;
                            this.removeListener("close", onClose);
                            const err = new makeError("The operation was aborted");
                            err.name = "AbortError";
                            defineDataProp(err, "code", "ABORT_ERR");
                            reject(err);
                        });
                    }
                    this.once("close", onClose);
                    super.question(query, opts, (answer) => {
                        if (settled) return;
                        settled = true;
                        this.removeListener("close", onClose);
                        if (abortSub) abortSub[Symbol.dispose]();
                        resolve(answer);
                    });
                });
            }
        }

        class ReadlineBatch {
            constructor(stream) {
                if (!stream || typeof stream.write !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "stream must be writable");
                }
                this._stream = stream;
                this._ops = [];
            }

            clearLine(dir) {
                this._ops.push(() => clearLineFn(this._stream, dir));
                return this;
            }

            clearScreenDown() {
                this._ops.push(() => clearScreenDownFn(this._stream));
                return this;
            }

            cursorTo(x, y) {
                this._ops.push(() => cursorToFn(this._stream, x, y));
                return this;
            }

            moveCursor(dx, dy) {
                this._ops.push(() => moveCursorFn(this._stream, dx, dy));
                return this;
            }

            rollback() {
                this._ops.length = 0;
                return this;
            }

            commit() {
                const ops = this._ops.splice(0);
                for (let i = 0; i < ops.length; i++) {
                    ops[i]();
                }
                return bootPromiseResolve();
            }
        }

        readlinePromisesMod = Object.freeze({
            Interface: PromisesInterface,
            Readline: ReadlineBatch,
            createInterface(options) {
                return new PromisesInterface(options);
            },
        });

        readlineMod = Object.freeze({
            Interface: ReadlineInterface,
            clearLine: clearLineFn,
            clearScreenDown: clearScreenDownFn,
            createInterface(inputOrOpts, output, completer, terminal) {
                return new ReadlineInterface(inputOrOpts, output, completer, terminal);
            },
            cursorTo: cursorToFn,
            emitKeypressEvents: emitKeypressEventsFn,
            moveCursor: moveCursorFn,
            promises: readlinePromisesMod,
        });
    }
