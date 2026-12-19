    // -------------------------------------------------------------------------
    // node:readline & node:readline/promises (V8 + QuickJS)
    // -------------------------------------------------------------------------
    let readlineMod = null;
    let readlinePromisesMod = null;

    {
        // Only EventEmitter, Buffer, Stream, and `process.stdin`/`stdout` are
        // used, so both engines share this implementation.
        const rlCharCodeAt = bootStringCharCodeAt;
        const rlStringSlice = stringSlice;
        const rlStringIndexOf = stringIndexOf;
        const rlToLowerCase = stringToLowerCase;
        const rlArrayIndexOf = bootProtos.arrayIndexOfIntrinsic;
        const rlArraySplice = bootProtos.arraySpliceIntrinsic;
        const rlArrayShift = bootProtos.arrayShiftIntrinsic;
        const rlArraySlice = bootProtos.arraySliceIntrinsic;
        const rlArrayPush = bootProtos.arrayPushIntrinsic;
        const rlArrayUnshift = bootProtos.arrayUnshift;
        const rlArrayJoin = bootProtos.arrayJoinIntrinsic;
        const rlArrayPop = bootProtos.arrayPop;
        const rlDateNow = bootProtos.dateNow;
        const keypressStates = new makeWeakMap();
        const RL_MAX_BUFFER_CHARS = 64 * 1024 * 1024;
        const RL_MAX_HISTORY_CHARS = 1048576;
        const RL_MAX_KEYPRESS_BUFFER = 256;
        const RL_MAX_CSI_PARAMS = 32;
        const RL_MAX_BATCH_OPS = 65536;

        function rlMakeNodeError(Ctor, code, message) {
            return makeNodeError(Ctor, code, message);
        }

        function rlValidateCallback(callback) {
            if (callback !== undefined && typeof callback !== "function") {
                throw rlMakeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"callback\" argument must be of type function");
            }
        }

        function clearLineFn(stream, dir, callback) {
            rlValidateCallback(callback);
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            const seq = dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K";
            return stream.write(seq, callback);
        }

        function clearScreenDownFn(stream, callback) {
            rlValidateCallback(callback);
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            return stream.write("\x1b[0J", callback);
        }

        function cursorToSequence(x, y) {
            const col = mathTrunc(x) + 1;
            return typeof y === "number" && numberIsFinite(y)
                ? `\x1b[${mathTrunc(y) + 1};${col}H`
                : `\x1b[${col}G`;
        }

        function cursorToFn(stream, x, y, callback) {
            let cb = callback;
            let row = y;
            if (typeof y === "function") {
                cb = y;
                row = undefined;
            }
            rlValidateCallback(cb);
            const xIsNumber = typeof x === "number";
            const yIsNumber = typeof row === "number";
            if ((xIsNumber && bootNumberIsNaN(x)) || (yIsNumber && bootNumberIsNaN(row))) {
                throw rlMakeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "The \"x\" argument must not be NaN");
            }
            if (!xIsNumber && !yIsNumber) {
                if (typeof cb === "function") scheduleMicrotask(cb);
                return true;
            }
            if (!xIsNumber && yIsNumber) {
                throw rlMakeNodeError(makeTypeError, "ERR_INVALID_CURSOR_POS", "The cursor position must not have y without x");
            }
            if (!stream || typeof stream.write !== "function") {
                if (typeof cb === "function") scheduleMicrotask(cb);
                return true;
            }
            const col = numberIsFinite(x) ? mathTrunc(x) + 1 : 1;
            const seq = yIsNumber && numberIsFinite(row)
                ? `\x1b[${mathTrunc(row) + 1};${col}H`
                : `\x1b[${col}G`;
            return stream.write(seq, cb);
        }

        function moveCursorSequence(dx, dy) {
            let seq = "";
            if (typeof dx === "number" && numberIsFinite(dx) && dx !== 0) {
                seq += dx > 0 ? `\x1b[${mathTrunc(dx)}C` : `\x1b[${mathTrunc(-dx)}D`;
            }
            if (typeof dy === "number" && numberIsFinite(dy) && dy !== 0) {
                seq += dy > 0 ? `\x1b[${mathTrunc(dy)}B` : `\x1b[${mathTrunc(-dy)}A`;
            }
            return seq;
        }

        function moveCursorFn(stream, dx, dy, callback) {
            rlValidateCallback(callback);
            if ((typeof dx === "number" && bootNumberIsNaN(dx)) || (typeof dy === "number" && bootNumberIsNaN(dy))) {
                throw rlMakeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "The \"dx\" argument must not be NaN");
            }
            if (!stream || typeof stream.write !== "function") {
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
            const seq = moveCursorSequence(dx, dy);
            if (seq.length > 0) {
                return stream.write(seq, callback);
            }
            if (typeof callback === "function") scheduleMicrotask(callback);
            return true;
        }

        function makeKeyObject(sequence, name, extra) {
            const opts = extra && typeof extra === "object" ? extra : {};
            return {
                sequence,
                name,
                ctrl: Boolean(ownOpt(opts, "ctrl")),
                meta: Boolean(ownOpt(opts, "meta")),
                shift: Boolean(ownOpt(opts, "shift")),
                code: ownOpt(opts, "code"),
            };
        }

        function keyForChar(ch) {
            const code = rlCharCodeAt(ch, 0);
            const name = ch === "\r" ? "return"
                : ch === "\n" ? "enter"
                : ch === "\t" ? "tab"
                : ch === "\x7f" || ch === "\b" ? "backspace"
                : ch === "\x1b" ? "escape"
                : code < 27 ? stringFromCharCode(code + 96)
                : rlToLowerCase(ch);
            const ctrl = code > 0 && code < 27 && ch !== "\r" && ch !== "\n" && ch !== "\t";
            return makeKeyObject(ch, name, {
                ctrl,
                shift: ch >= "A" && ch <= "Z",
                code: name,
            });
        }

        function modifierFlags(param) {
            const mod = param === undefined ? 1 : param;
            return {
                shift: mod === 2 || mod === 4 || mod === 6 || mod === 8,
                meta: mod === 3 || mod === 4 || mod === 7 || mod === 8,
                ctrl: mod === 5 || mod === 6 || mod === 7 || mod === 8,
            };
        }

        function parseNextKey(text, force, startIdx = 0) {
            const first = rlStringSlice(text, startIdx, startIdx + 1);
            if (first !== "\x1b") {
                return { consumed: 1, key: keyForChar(first), str: first };
            }
            if (text.length === startIdx + 1) {
                return force
                    ? { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined }
                    : { incomplete: true };
            }
            const second = rlStringSlice(text, startIdx + 1, startIdx + 2);
            if (second === "[") {
                let i = startIdx + 2;
                while (i < text.length && i - startIdx < RL_MAX_KEYPRESS_BUFFER) {
                    const code = rlCharCodeAt(text, i);
                    if (code >= 0x40 && code <= 0x7e) break;
                    if (code < 0x20 || code > 0x3f) break;
                    i += 1;
                }
                if (i - startIdx >= RL_MAX_KEYPRESS_BUFFER) {
                    return { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined };
                }
                if (i >= text.length) {
                    return force
                        ? { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined }
                        : { incomplete: true };
                }
                const final = rlStringSlice(text, i, i + 1);
                const finalCode = rlCharCodeAt(text, i);
                if (finalCode < 0x40 || finalCode > 0x7e) {
                    return { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined };
                }
                const seq = rlStringSlice(text, startIdx, i + 1);
                const paramsText = rlStringSlice(text, startIdx + 2, i);
                let parts = paramsText.length > 0 ? bootProtos.stringSplitIntrinsic(paramsText, ";", RL_MAX_CSI_PARAMS) : [];
                if (parts.length > RL_MAX_CSI_PARAMS) parts = rlArraySlice(parts, 0, RL_MAX_CSI_PARAMS);
                const nums = [];
                for (let pi = 0; pi < parts.length; pi++) {
                    const part = parts[pi];
                    const value = Number(part);
                    rlArrayPush(nums, part === "" || bootNumberIsNaN(value) ? undefined : value);
                }
                const mods = modifierFlags(nums[1]);
                let name;
                if (final === "~") {
                    const table = {
                        __proto__: null,
                        1: "home", 2: "insert", 3: "delete", 4: "end", 5: "pageup", 6: "pagedown",
                        7: "home", 8: "end", 11: "f1", 12: "f2", 13: "f3", 14: "f4", 15: "f5",
                        17: "f6", 18: "f7", 19: "f8", 20: "f9", 21: "f10", 23: "f11", 24: "f12",
                        25: "f13", 26: "f14", 28: "f15", 29: "f16", 31: "f17", 32: "f18", 33: "f19", 34: "f20",
                    };
                    name = table[nums[0]];
                } else if (final === "A") name = "up";
                else if (final === "B") name = "down";
                else if (final === "C") name = "right";
                else if (final === "D") name = "left";
                else if (final === "E") name = nums[0] === undefined && stringStartsWith(paramsText, "[") ? "f5" : "clear";
                else if (final === "F") name = "end";
                else if (final === "H") name = "home";
                else if (final === "Z") name = "tab";
                if (stringStartsWith(paramsText, "[") && final >= "A" && final <= "E") {
                    const fTable = { __proto__: null, A: "f1", B: "f2", C: "f3", D: "f4", E: "f5" };
                    name = fTable[final];
                }
                const key = makeKeyObject(seq, name, {
                    ctrl: final === "Z" ? false : mods.ctrl,
                    meta: mods.meta,
                    shift: final === "Z" ? true : mods.shift,
                    code: name,
                });
                return { consumed: i + 1 - startIdx, key, str: undefined };
            }
            if (second === "O") {
                if (text.length < startIdx + 3) {
                    return force
                        ? { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined }
                        : { incomplete: true };
                }
                const third = rlStringSlice(text, startIdx + 2, startIdx + 3);
                const table = {
                    __proto__: null,
                    A: "up", B: "down", C: "right", D: "left", H: "home", F: "end",
                    P: "f1", Q: "f2", R: "f3", S: "f4",
                };
                const name = table[third];
                return {
                    consumed: 3,
                    key: makeKeyObject(rlStringSlice(text, startIdx, startIdx + 3), name, { code: name }),
                    str: undefined,
                };
            }
            if (second === "\x1b") {
                return { consumed: 1, key: makeKeyObject("\x1b", "escape", { code: "escape" }), str: undefined };
            }
            const key = keyForChar(second);
            key.sequence = rlStringSlice(text, startIdx, startIdx + 2);
            key.meta = true;
            return { consumed: 2, key, str: second };
        }

        function flushKeypressBuffer(stream) {
            const state = weakMapGet(keypressStates, stream);
            if (!state) return;
            state.timer = null;
            while (state.buffer.length > 0) {
                const buffer = state.buffer;
                const parsed = parseNextKey(buffer, true, 0);
                if (parsed.incomplete) break;
                // Advance BEFORE emitting so re-entrant data or throwing
                // listeners never re-parse consumed characters.
                state.buffer = parsed.consumed >= buffer.length ? "" : rlStringSlice(buffer, parsed.consumed);
                stream.emit("keypress", parsed.str, parsed.key);
            }
        }

        function keypressOnData(stream, chunk) {
            const state = weakMapGet(keypressStates, stream);
            if (!state || !state.attached) return;
            const str = typeof chunk === "string"
                ? chunk
                : host.bufferEncode(toBytes(chunk, "utf8"), "utf8");
            state.buffer += str;
            if (state.timer !== null && timersMod && typeof timersMod.clearTimeout === "function") {
                timersMod.clearTimeout(state.timer);
                state.timer = null;
            }
            while (state.buffer.length > 0) {
                const buffer = state.buffer;
                const parsed = parseNextKey(buffer, false, 0);
                if (parsed.incomplete) {
                    if (buffer.length > RL_MAX_KEYPRESS_BUFFER) {
                        state.buffer = rlStringSlice(buffer, 1);
                        const escapeKey = makeKeyObject("\x1b", "escape", { code: "escape" });
                        stream.emit("keypress", undefined, escapeKey);
                        continue;
                    }
                    const timeout = state.iface && typeof state.iface.escapeCodeTimeout === "number" && state.iface.escapeCodeTimeout >= 0
                        ? state.iface.escapeCodeTimeout
                        : 500;
                    if (timersMod && typeof timersMod.setTimeout === "function") {
                        state.timer = timersMod.setTimeout(() => flushKeypressBuffer(stream), timeout);
                        if (state.timer && typeof state.timer.unref === "function") state.timer.unref();
                    }
                    break;
                }
                state.buffer = parsed.consumed >= buffer.length ? "" : rlStringSlice(buffer, parsed.consumed);
                stream.emit("keypress", parsed.str, parsed.key);
            }
        }

        function detachKeypressEvents(stream) {
            const state = weakMapGet(keypressStates, stream);
            if (!state || !state.attached) return;
            state.attached = false;
            state.buffer = "";
            if (state.timer !== null && timersMod && typeof timersMod.clearTimeout === "function") {
                timersMod.clearTimeout(state.timer);
                state.timer = null;
            }
            if (typeof stream.removeListener === "function") {
                stream.removeListener("data", state.handler);
                if (state.cleanupHandler) {
                    stream.removeListener("end", state.cleanupHandler);
                    stream.removeListener("close", state.cleanupHandler);
                }
            }
        }

        function attachKeypressEvents(stream, iface) {
            const state = weakMapGet(keypressStates, stream);
            if (!state) return;
            if (iface) state.iface = iface;
            if (state.attached) return;
            state.attached = true;
            stream.on("data", state.handler);
        }

        function emitKeypressEventsFn(stream, iface) {
            if (!stream || typeof stream.on !== "function") {
                return;
            }
            let state = weakMapGet(keypressStates, stream);
            if (!state) {
                state = {
                    attached: false,
                    hooksAttached: false,
                    buffer: "",
                    timer: null,
                    iface: iface || null,
                    handler: (chunk) => keypressOnData(stream, chunk),
                    cleanupHandler: null,
                };
                weakMapSet(keypressStates, stream, state);
            }
            if (iface) state.iface = iface;
            const hasKeypressListeners = typeof stream.listenerCount === "function"
                && stream.listenerCount("keypress") > 0;
            if (hasKeypressListeners) {
                attachKeypressEvents(stream, iface);
            }
            if (!state.cleanupHandler && typeof stream.on === "function") {
                state.cleanupHandler = () => {
                    // Clear the pending escape timer/buffer so a closed or
                    // ended stream never leaks it.
                    if (state.timer !== null && timersMod && typeof timersMod.clearTimeout === "function") {
                        timersMod.clearTimeout(state.timer);
                        state.timer = null;
                    }
                    state.buffer = "";
                    detachKeypressEvents(stream);
                };
                stream.on("end", state.cleanupHandler);
                stream.on("close", state.cleanupHandler);
            }
            if (!state.hooksAttached && typeof stream.listenerCount === "function" && typeof stream.on === "function") {
                state.hooksAttached = true;
                stream.on("newListener", (eventName) => {
                    if (eventName === "keypress") attachKeypressEvents(stream, state.iface);
                });
                stream.on("removeListener", (eventName) => {
                    if (eventName === "keypress" && stream.listenerCount("keypress") === 0) {
                        detachKeypressEvents(stream);
                    }
                });
            }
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
                this._inputStream = this.input;
                this.output = ownOpt(opts, "output") ?? null;
                this.completer = ownOpt(opts, "completer");
                this.terminal = Boolean(ownOpt(opts, "terminal") ?? (this.output && this.output.isTTY));
                const promptOpt = ownOpt(opts, "prompt");
                this._prompt = promptOpt !== undefined ? String(promptOpt) : "> ";
                const historyOpt = ownOpt(opts, "history");
                if (historyOpt !== undefined && !arrayIsArray(historyOpt)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"history\" argument must be of type Array");
                }
                if (historyOpt !== undefined) {
                    for (let hi = 0; hi < historyOpt.length; hi++) {
                        if (typeof historyOpt[hi] !== "string") {
                            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"history\" argument must be an array of strings");
                        }
                    }
                }
                this.history = historyOpt !== undefined ? bootProtos.arraySliceIntrinsic(historyOpt) : [];
                const historySizeOpt = ownOpt(opts, "historySize");
                if (historySizeOpt !== undefined && typeof historySizeOpt !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"historySize\" argument must be of type number");
                }
                if (typeof historySizeOpt === "number" && bootNumberIsNaN(historySizeOpt)) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The \"historySize\" argument must not be NaN");
                }
                this.historySize = historySizeOpt === undefined ? 30 : historySizeOpt;
                this.removeHistoryDuplicates = Boolean(ownOpt(opts, "removeHistoryDuplicates"));
                const crlfDelayOpt = ownOpt(opts, "crlfDelay");
                this.crlfDelay = typeof crlfDelayOpt === "number" && !bootNumberIsNaN(crlfDelayOpt)
                    ? mathMax(100, crlfDelayOpt)
                    : 100;
                const tabSizeOpt = ownOpt(opts, "tabSize");
                this.tabSize = typeof tabSizeOpt === "number" && tabSizeOpt >= 1 ? tabSizeOpt : 8;
                const escapeTimeoutOpt = ownOpt(opts, "escapeCodeTimeout");
                this.escapeCodeTimeout = typeof escapeTimeoutOpt === "number" && escapeTimeoutOpt >= 0
                    ? escapeTimeoutOpt
                    : 500;
                this.line = "";
                this.cursor = 0;
                this.closed = false;
                this._paused = false;
                this._buffer = "";
                this._pendingEscape = "";
                this._discardingOversizedLine = false;
                this._lastOversizedLineError = null;
                this._sawCrAt = 0;
                this._questionQueue = [];
                this._decoder = new StringDecoder("utf8");
                this._historyIndex = -1;
                this._lineIterator = null;

                this._onData = (chunk) => {
                    if (this.closed) return;
                    const text = typeof chunk === "string" ? chunk : this._decoder.write(toBytes(chunk, "utf8"));
                    this._feed(text);
                };
                this._onEnd = () => {
                    if (this.closed) return;
                    this._pendingEscape = "";
                    if (!this._discardingOversizedLine && this._buffer.length > 0) {
                        const last = this._buffer;
                        this._buffer = "";
                        this._emitLine(last);
                    }
                    this.close();
                };
                this._onError = (err) => {
                    this.emit("error", err);
                };
                this._onKeypress = (_str, key) => {
                    this._ttyKey(_str, key);
                };

                this.input.on("data", this._onData);
                this.input.on("end", this._onEnd);
                this.input.on("error", this._onError);
                if (this.terminal) {
                    if (typeof this.input.setRawMode === "function") {
                        try { this.input.setRawMode(true); } catch { /* best effort */ }
                    }
                    // Raw input keeps flowing through _feed (which emits
                    // "line" events, including control characters that
                    // consumers such as node:repl inspect). Key-by-key
                    // editing is available through write(data, key) and
                    // through an explicit emitKeypressEvents() call.
                }

                const signal = ownOpt(opts, "signal");
                if (signal) {
                    if (typeof signal.addEventListener !== "function" || typeof signal.removeEventListener !== "function") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"signal\" argument must be an AbortSignal");
                    }
                    if (signal.aborted) {
                        scheduleMicrotask(() => this.close());
                    } else {
                        this._abortSub = addAbortListener(signal, () => this.close());
                    }
                }
            }

            _emitOversizedLineError() {
                const err = makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "Line exceeds the maximum length of " + RL_MAX_BUFFER_CHARS + " characters",
                );
                this._lastOversizedLineError = err;
                if (typeof this.listenerCount === "function" && this.listenerCount("error") > 0) {
                    this.emit("error", err);
                } else {
                    throw err;
                }
            }

            _feed(text) {
                if (this.closed || typeof text !== "string") return;
                if (this._pendingEscape.length > 0) {
                    text = this._pendingEscape + text;
                    this._pendingEscape = "";
                }
                // Terminal key handling (NREPL-24). In raw terminal mode
                // control bytes must be decoded here rather than becoming
                // line text: Ctrl+C emits "SIGINT" (clearing the partial
                // line), Ctrl+D at an empty line closes (or, in REPL
                // editor mode, finishes the buffer via a synthetic
                // line), and editing escape sequences (arrows incl.
                // history navigation, home/end/delete) drive _ttyKey.
                // While a REPL `.load` is in flight (`_loadingFile`)
                // input is verbatim source and none of this applies.
                if (this.terminal && !this._loadingFile) {
                    this._feedTerminal(text);
                    return;
                }
                this._feedPlain(text);
            }

            // Index-based terminal decoding: the cursor advances through
            // the chunk in place (no prefix re-feeding or quadratic
            // slicing). Incomplete escape sequences at a chunk boundary
            // are buffered in `_pendingEscape` and prepended to the next
            // chunk by `_feed`.
            _feedTerminal(text) {
                let pos = 0;
                // Cached next-occurrence positions keep the total scan
                // strictly O(N): a character is re-searched only when
                // its cached position has been passed, and -1 (absent
                // from the rest of the chunk) stays -1 forever.
                let next3 = rlStringIndexOf(text, "\x03", 0);
                let next4 = rlStringIndexOf(text, "\x04", 0);
                let nextEsc = rlStringIndexOf(text, "\x1b", 0);
                while (pos < text.length) {
                    if (this.closed) return;
                    if (next3 !== -1 && next3 < pos) next3 = rlStringIndexOf(text, "\x03", pos);
                    if (next4 !== -1 && next4 < pos) next4 = rlStringIndexOf(text, "\x04", pos);
                    if (nextEsc !== -1 && nextEsc < pos) nextEsc = rlStringIndexOf(text, "\x1b", pos);
                    let idx = -1;
                    let ch = "";
                    if (next3 !== -1 && (idx === -1 || next3 < idx)) { idx = next3; ch = "\x03"; }
                    if (next4 !== -1 && (idx === -1 || next4 < idx)) { idx = next4; ch = "\x04"; }
                    if (nextEsc !== -1 && (idx === -1 || nextEsc < idx)) { idx = nextEsc; ch = "\x1b"; }
                    if (idx === -1) break;
                    if (idx > pos) {
                        this._feedTerminalText(rlStringSlice(text, pos, idx));
                        if (this.closed) return;
                        pos = idx;
                    }
                    if (ch === "\x03") {
                        this._buffer = "";
                        this.line = "";
                        this.cursor = 0;
                        this._discardingOversizedLine = false;
                        this.emit("SIGINT");
                        pos = idx + 1;
                    } else if (ch === "\x04") {
                        if (this.editorMode) {
                            this._emitLine("\x04");
                        } else if (this._buffer.length === 0 && this.line.length === 0) {
                            this.close();
                            return;
                        }
                        pos = idx + 1;
                    } else {
                        const parsed = parseNextKey(text, false, idx);
                        if (parsed.incomplete) {
                            this._pendingEscape = rlStringSlice(text, idx);
                            return;
                        }
                        const editable = parsed && parsed.key
                            && typeof parsed.key.name === "string"
                            && (parsed.key.name === "up" || parsed.key.name === "down"
                                || parsed.key.name === "left" || parsed.key.name === "right"
                                || parsed.key.name === "home" || parsed.key.name === "end"
                                || parsed.key.name === "delete");
                        if (editable) {
                            // While discarding an oversized line, ignore
                            // every editing key: an Up-arrow must not
                            // restore history into this.line (which the
                            // next line would then emit).
                            if (!this._discardingOversizedLine) {
                                this._ttyKey(parsed.str, parsed.key);
                                if (!this.closed) this._buffer = this.line;
                            }
                            pos = idx + parsed.consumed;
                        } else if (
                            rlStringSlice(text, idx + 1, idx + 2) === "["
                            || rlStringSlice(text, idx + 1, idx + 2) === "O"
                        ) {
                            // Consume the full non-editable CSI/SS3
                            // sequence instead of inserting its tail.
                            pos = idx + parsed.consumed;
                        } else {
                            // Stray escape: drop the ESC byte only.
                            pos = idx + 1;
                        }
                    }
                }
                if (pos < text.length && !this.closed) {
                    this._feedTerminalText(rlStringSlice(text, pos));
                }
            }

            // Ordinary raw-terminal text: characters insert at the
            // cursor (not always at end of line), backspace (\x7f/\x08)
            // deletes left of the cursor, and line terminators emit the
            // whole line. An oversized line is discarded wholesale --
            // never truncated to a tail that could execute as a
            // different program -- and discard mode lasts until the
            // next line delimiter.
            _feedTerminalText(text) {
                if (this.closed || text.length === 0) return;
                let pos = 0;
                if (this._sawCrAt > 0 && text.length > 0) {
                    const sawAt = this._sawCrAt;
                    this._sawCrAt = 0;
                    if (
                        rlCharCodeAt(text, 0) === 10
                        && (this.crlfDelay === Infinity || rlDateNow() - sawAt <= this.crlfDelay)
                    ) {
                        pos = 1;
                    }
                }
                // Cached next-occurrence positions keep the total scan
                // strictly O(N): a character is re-searched only when
                // its cached position has been passed, and -1 (absent
                // from the rest of the chunk) stays -1 forever.
                let nextNl = rlStringIndexOf(text, "\n", pos);
                let nextCr = rlStringIndexOf(text, "\r", pos);
                let nextLs = rlStringIndexOf(text, "\u2028", pos);
                let nextPs = rlStringIndexOf(text, "\u2029", pos);
                let nextDel = rlStringIndexOf(text, "\x7f", pos);
                let nextBs = rlStringIndexOf(text, "\x08", pos);
                while (pos < text.length) {
                    if (this.closed) return;
                    if (nextNl !== -1 && nextNl < pos) nextNl = rlStringIndexOf(text, "\n", pos);
                    if (nextCr !== -1 && nextCr < pos) nextCr = rlStringIndexOf(text, "\r", pos);
                    if (nextLs !== -1 && nextLs < pos) nextLs = rlStringIndexOf(text, "\u2028", pos);
                    if (nextPs !== -1 && nextPs < pos) nextPs = rlStringIndexOf(text, "\u2029", pos);
                    if (nextDel !== -1 && nextDel < pos) nextDel = rlStringIndexOf(text, "\x7f", pos);
                    if (nextBs !== -1 && nextBs < pos) nextBs = rlStringIndexOf(text, "\x08", pos);
                    if (this._discardingOversizedLine) {
                        let didx = -1;
                        let dcode = 0;
                        if (nextNl !== -1 && (didx === -1 || nextNl < didx)) { didx = nextNl; dcode = rlCharCodeAt(text, nextNl); }
                        if (nextCr !== -1 && (didx === -1 || nextCr < didx)) { didx = nextCr; dcode = rlCharCodeAt(text, nextCr); }
                        if (nextLs !== -1 && (didx === -1 || nextLs < didx)) { didx = nextLs; dcode = rlCharCodeAt(text, nextLs); }
                        if (nextPs !== -1 && (didx === -1 || nextPs < didx)) { didx = nextPs; dcode = rlCharCodeAt(text, nextPs); }
                        if (didx === -1) return;
                        this._discardingOversizedLine = false;
                        // Clear editor state so no stale line content
                        // can leak into the next line.
                        this._buffer = "";
                        this.line = "";
                        this.cursor = 0;
                        if (dcode === 13) {
                            if (didx + 1 < text.length && rlCharCodeAt(text, didx + 1) === 10) {
                                pos = didx + 2;
                            } else {
                                pos = didx + 1;
                                this._sawCrAt = rlDateNow();
                            }
                        } else {
                            pos = didx + 1;
                        }
                        continue;
                    }
                    let idx = -1;
                    let kind = "";
                    if (nextNl !== -1 && (idx === -1 || nextNl < idx)) { idx = nextNl; kind = "\n"; }
                    if (nextCr !== -1 && (idx === -1 || nextCr < idx)) { idx = nextCr; kind = "\r"; }
                    if (nextLs !== -1 && (idx === -1 || nextLs < idx)) { idx = nextLs; kind = "\u2028"; }
                    if (nextPs !== -1 && (idx === -1 || nextPs < idx)) { idx = nextPs; kind = "\u2029"; }
                    if (nextDel !== -1 && (idx === -1 || nextDel < idx)) { idx = nextDel; kind = "\x7f"; }
                    if (nextBs !== -1 && (idx === -1 || nextBs < idx)) { idx = nextBs; kind = "\x08"; }
                    const end = idx === -1 ? text.length : idx;
                    if (end > pos) {
                        const chunk = rlStringSlice(text, pos, end);
                        if (this.cursor === this.line.length) {
                            // Append-at-end fast path: one concatenation
                            // instead of slicing both sides around the
                            // cursor (keeps large pastes linear).
                            this.line += chunk;
                        } else {
                            this.line = rlStringSlice(this.line, 0, this.cursor)
                                + chunk + rlStringSlice(this.line, this.cursor);
                        }
                        this.cursor += chunk.length;
                        this._buffer = this.line;
                        pos = end;
                        if (this.line.length > RL_MAX_BUFFER_CHARS) {
                            this._discardingOversizedLine = true;
                            this.line = "";
                            this._buffer = "";
                            this.cursor = 0;
                            this._emitOversizedLineError();
                            continue;
                        }
                        if (idx === -1) break;
                    }
                    if (idx === -1) break;
                    if (kind === "\x7f" || kind === "\x08") {
                        if (this.cursor > 0) {
                            this.line = rlStringSlice(this.line, 0, this.cursor - 1)
                                + rlStringSlice(this.line, this.cursor);
                            this.cursor -= 1;
                            this._buffer = this.line;
                        }
                        pos = idx + 1;
                        continue;
                    }
                    const lineToEmit = this.line;
                    this.line = "";
                    this._buffer = "";
                    this.cursor = 0;
                    const code = rlCharCodeAt(text, idx);
                    if (code === 13) {
                        if (idx + 1 < text.length && rlCharCodeAt(text, idx + 1) === 10) {
                            pos = idx + 2;
                        } else {
                            pos = idx + 1;
                            this._sawCrAt = rlDateNow();
                        }
                    } else {
                        pos = idx + 1;
                    }
                    this._emitLine(lineToEmit);
                }
            }

            _feedPlain(text) {
                const lines = [];
                let oversizedLines = 0;
                let start = 0;
                if (this._sawCrAt > 0 && text.length > 0) {
                    const sawAt = this._sawCrAt;
                    this._sawCrAt = 0;
                    if (
                        rlCharCodeAt(text, 0) === 10
                        && (this.crlfDelay === Infinity || rlDateNow() - sawAt <= this.crlfDelay)
                    ) {
                        start = 1;
                    }
                }
                let buffer = this._buffer;
                let i = start;
                // Cached next-occurrence positions (see _feedTerminalText):
                // re-search only when a cached position has been passed;
                // -1 stays -1 for the rest of the chunk.
                let nextNl = rlStringIndexOf(text, "\n", i);
                let nextCr = rlStringIndexOf(text, "\r", i);
                let nextLs = rlStringIndexOf(text, "\u2028", i);
                let nextPs = rlStringIndexOf(text, "\u2029", i);
                if (this._discardingOversizedLine) {
                    let didx = -1;
                    let dcode = 0;
                    if (nextNl !== -1 && (didx === -1 || nextNl < didx)) { didx = nextNl; dcode = rlCharCodeAt(text, nextNl); }
                    if (nextCr !== -1 && (didx === -1 || nextCr < didx)) { didx = nextCr; dcode = rlCharCodeAt(text, nextCr); }
                    if (nextLs !== -1 && (didx === -1 || nextLs < didx)) { didx = nextLs; dcode = rlCharCodeAt(text, nextLs); }
                    if (nextPs !== -1 && (didx === -1 || nextPs < didx)) { didx = nextPs; dcode = rlCharCodeAt(text, nextPs); }
                    if (didx === -1) {
                        this._buffer = "";
                        this.line = "";
                        this.cursor = 0;
                        return;
                    }
                    this._discardingOversizedLine = false;
                    buffer = "";
                    if (dcode === 13) {
                        if (didx + 1 < text.length && rlCharCodeAt(text, didx + 1) === 10) {
                            i = didx + 2;
                        } else {
                            i = didx + 1;
                            this._sawCrAt = rlDateNow();
                        }
                    } else {
                        i = didx + 1;
                    }
                    start = i;
                }
                while (i < text.length) {
                    if (nextNl !== -1 && nextNl < i) nextNl = rlStringIndexOf(text, "\n", i);
                    if (nextCr !== -1 && nextCr < i) nextCr = rlStringIndexOf(text, "\r", i);
                    if (nextLs !== -1 && nextLs < i) nextLs = rlStringIndexOf(text, "\u2028", i);
                    if (nextPs !== -1 && nextPs < i) nextPs = rlStringIndexOf(text, "\u2029", i);
                    let idx = -1;
                    let code = 0;
                    if (nextNl !== -1 && (idx === -1 || nextNl < idx)) { idx = nextNl; code = rlCharCodeAt(text, nextNl); }
                    if (nextCr !== -1 && (idx === -1 || nextCr < idx)) { idx = nextCr; code = rlCharCodeAt(text, nextCr); }
                    if (nextLs !== -1 && (idx === -1 || nextLs < idx)) { idx = nextLs; code = rlCharCodeAt(text, nextLs); }
                    if (nextPs !== -1 && (idx === -1 || nextPs < idx)) { idx = nextPs; code = rlCharCodeAt(text, nextPs); }
                    if (idx === -1) break;
                    const seg = rlStringSlice(text, start, idx);
                    const completed = buffer.length > 0 ? buffer + seg : seg;
                    if (completed.length > RL_MAX_BUFFER_CHARS) {
                        // Discard the whole oversized line; never emit
                        // a truncated tail as a different program.
                        oversizedLines += 1;
                    } else {
                        rlArrayPush(lines, completed);
                    }
                    buffer = "";
                    if (code === 13) {
                        if (idx + 1 < text.length && rlCharCodeAt(text, idx + 1) === 10) {
                            i = idx + 2;
                        } else {
                            i = idx + 1;
                            this._sawCrAt = rlDateNow();
                        }
                    } else {
                        i = idx + 1;
                    }
                    start = i;
                }
                if (start < text.length) {
                    buffer += rlStringSlice(text, start);
                }
                if (buffer.length > RL_MAX_BUFFER_CHARS) {
                    this._discardingOversizedLine = true;
                    buffer = "";
                    oversizedLines += 1;
                }
                this._buffer = buffer;
                this.line = buffer;
                this.cursor = buffer.length;
                for (let li = 0; li < lines.length; li++) {
                    this._emitLine(lines[li]);
                    if (this.closed) {
                        this._buffer = "";
                        this.line = "";
                        this.cursor = 0;
                        return;
                    }
                }
                for (let oi = 0; oi < oversizedLines; oi++) {
                    this._emitOversizedLineError();
                }
                this.line = this._buffer;
                this.cursor = this._buffer.length;
            }

            _ttyKey(str, key) {
                if (this.closed || !key || typeof key !== "object") return;
                const name = key.name;
                // Defense in depth for the write()/keypress paths:
                // editing keys are ignored while discarding an
                // oversized line (see _feedTerminal).
                if (this._discardingOversizedLine && typeof name === "string"
                    && (name === "up" || name === "down" || name === "left" || name === "right"
                        || name === "home" || name === "end" || name === "delete"
                        || name === "backspace" || name === "tab" || name === "insert"
                        || name === "pageup" || name === "pagedown" || name === "clear"
                        || (key.ctrl && (name === "a" || name === "e" || name === "u" || name === "k")))) {
                    return;
                }
                if (key.ctrl && name === "c") {
                    this.close();
                    return;
                }
                if (key.ctrl && name === "d" && this.line.length === 0) {
                    this.close();
                    return;
                }
                if (key.ctrl && name === "a") { this.cursor = 0; return; }
                if (key.ctrl && name === "e") { this.cursor = this.line.length; return; }
                if (key.ctrl && name === "u") {
                    this.line = "";
                    this.cursor = 0;
                    return;
                }
                if (key.ctrl && name === "k") {
                    this.line = rlStringSlice(this.line, 0, this.cursor);
                    return;
                }
                switch (name) {
                    case "return":
                    case "enter": {
                        const line = this.line;
                        this.line = "";
                        this.cursor = 0;
                        this._buffer = "";
                        this._historyIndex = -1;
                        this._emitLine(line);
                        return;
                    }
                    case "backspace":
                        if (this.cursor > 0) {
                            this.line = rlStringSlice(this.line, 0, this.cursor - 1) + rlStringSlice(this.line, this.cursor);
                            this.cursor -= 1;
                        }
                        return;
                    case "delete":
                        if (this.cursor < this.line.length) {
                            this.line = rlStringSlice(this.line, 0, this.cursor) + rlStringSlice(this.line, this.cursor + 1);
                        }
                        return;
                    case "tab": {
                        if (typeof this.completer !== "function") return;
                        let completionResult;
                        try {
                            completionResult = this.completer(this.line, this.cursor);
                        } catch {
                            return;
                        }
                        const applyCompletion = (result) => {
                            if (this.closed) return;
                            if (!result || !arrayIsArray(result[0]) || result[0].length === 0) return;
                            const completions = result[0];
                            const startPos = typeof result[1] === "number" ? result[1] : 0;
                            let insertion = completions[0];
                            if (completions.length > 1) {
                                insertion = completions[0];
                                for (let ci = 1; ci < completions.length; ci++) {
                                    const cand = completions[ci];
                                    let common = 0;
                                    while (
                                        common < insertion.length
                                        && common < cand.length
                                        && insertion[common] === cand[common]
                                    ) {
                                        common += 1;
                                    }
                                    insertion = rlStringSlice(insertion, 0, common);
                                }
                            }
                            this.line = rlStringSlice(this.line, 0, startPos) + insertion + rlStringSlice(this.line, this.cursor);
                            this.cursor = startPos + insertion.length;
                        };
                        if (completionResult && typeof completionResult.then === "function") {
                            bootPromiseThen(bootPromiseResolve(completionResult), applyCompletion, () => {});
                        } else {
                            applyCompletion(completionResult);
                        }
                        return;
                    }
                    case "left":
                        if (key.meta) {
                            let pos = this.cursor;
                            while (pos > 0 && this.line[pos - 1] === " ") pos -= 1;
                            while (pos > 0 && this.line[pos - 1] !== " ") pos -= 1;
                            this.cursor = pos;
                        } else {
                            this.cursor = mathMax(0, this.cursor - 1);
                        }
                        return;
                    case "right":
                        if (key.meta) {
                            let pos = this.cursor;
                            while (pos < this.line.length && this.line[pos] === " ") pos += 1;
                            while (pos < this.line.length && this.line[pos] !== " ") pos += 1;
                            this.cursor = pos;
                        } else {
                            this.cursor = mathMin(this.line.length, this.cursor + 1);
                        }
                        return;
                    case "home":
                        this.cursor = 0;
                        return;
                    case "end":
                        this.cursor = this.line.length;
                        return;
                    case "up":
                        // History is most-recent-first: Up walks toward
                        // older entries (index increases), Down back
                        // toward the newest and finally the empty line.
                        if (this.history.length > 0) {
                            if (this._historyIndex === -1) this._historyIndex = 0;
                            else this._historyIndex = mathMin(this.history.length - 1, this._historyIndex + 1);
                            this.line = this.history[this._historyIndex];
                            this.cursor = this.line.length;
                        }
                        return;
                    case "down":
                        if (this._historyIndex !== -1) {
                            if (this._historyIndex === 0) {
                                this._historyIndex = -1;
                                this.line = "";
                            } else {
                                this._historyIndex -= 1;
                                this.line = this.history[this._historyIndex];
                            }
                            this.cursor = this.line.length;
                        }
                        return;
                    default:
                        break;
                }
                if (
                    typeof str === "string"
                    && str.length > 0
                    && !key.ctrl
                    && !key.meta
                    && rlCharCodeAt(str, 0) >= 0x20
                ) {
                    const insertText = typeof name === "string" && name.length === 1 ? str : str;
                    this.line = rlStringSlice(this.line, 0, this.cursor) + insertText + rlStringSlice(this.line, this.cursor);
                    this.cursor += insertText.length;
                }
            }

            _emitLine(line) {
                if (this.terminal && this.historySize > 0 && line.length > 0 && line.length <= RL_MAX_HISTORY_CHARS) {
                    const hist = this.history;
                    if (hist.length === 0 || hist[0] !== line) {
                        if (this.removeHistoryDuplicates) {
                            const existing = rlArrayIndexOf(hist, line);
                            if (existing !== -1) rlArraySplice(hist, existing, 1);
                        }
                        rlArrayUnshift(hist, line);
                        while (hist.length > this.historySize) rlArrayPop(hist);
                        let totalChars = 0;
                        for (let hi = 0; hi < hist.length; hi++) {
                            totalChars += typeof hist[hi] === "string" ? hist[hi].length : 0;
                        }
                        while (totalChars > RL_MAX_HISTORY_CHARS && hist.length > 1) {
                            const lastEntry = hist[hist.length - 1];
                            totalChars -= typeof lastEntry === "string" ? lastEntry.length : 0;
                            rlArrayPop(hist);
                        }
                        this.emit("history", hist);
                    }
                }
                this._historyIndex = -1;
                if (this._questionQueue.length > 0) {
                    const entry = rlArrayShift(this._questionQueue);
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
                if (this.closed) {
                    throw makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed");
                }
                if (typeof cb !== "function") {
                    return;
                }
                const signal = ownOpt(opts, "signal");
                if (signal && (typeof signal.addEventListener !== "function" || typeof signal.removeEventListener !== "function")) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"signal\" argument must be an AbortSignal");
                }
                if (signal && signal.aborted) {
                    return;
                }
                if (this._paused) this.resume();
                if (this.output && typeof this.output.write === "function" && query) {
                    this.output.write(String(query));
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
                if (signal) {
                    abortSub = addAbortListener(signal, () => {
                        settled = true;
                        const idx = rlArrayIndexOf(this._questionQueue, entry);
                        if (idx !== -1) rlArraySplice(this._questionQueue, idx, 1);
                    });
                }
                rlArrayPush(this._questionQueue, entry);
            }

            write(data, key) {
                if (this.closed) {
                    throw makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed");
                }
                if (key && typeof key === "object") {
                    this._ttyKey(typeof data === "string" ? data : undefined, key);
                    return;
                }
                if (typeof data === "string") {
                    this._feed(data);
                } else if (data !== null && data !== undefined) {
                    this._feed(this._decoder.write(toBytes(data, "utf8")));
                }
            }

            pause() {
                if (this.closed) {
                    throw makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed");
                }
                if (this._paused) return this;
                this._paused = true;
                const input = this._inputStream || this.input;
                if (input && typeof input.pause === "function") input.pause();
                this.emit("pause");
                return this;
            }

            resume() {
                if (this.closed) {
                    throw makeNodeError(makeError, "ERR_USE_AFTER_CLOSE", "readline was closed");
                }
                if (!this._paused) return this;
                this._paused = false;
                const input = this._inputStream || this.input;
                if (input && typeof input.resume === "function") input.resume();
                this.emit("resume");
                return this;
            }

            getCursorPos() {
                const upto = this.cursor > 0 ? rlStringSlice(this.line || "", 0, this.cursor) : "";
                const text = this._prompt + upto;
                const tabSize = typeof this.tabSize === "number" && this.tabSize > 0 ? this.tabSize : 8;
                let rows = 0;
                let cols = 0;
                let i = 0;
                while (i < text.length) {
                    const code = rlCharCodeAt(text, i);
                    if (code === 10) {
                        rows += 1;
                        cols = 0;
                        i += 1;
                        continue;
                    }
                    if (code === 13) {
                        cols = 0;
                        i += 1;
                        continue;
                    }
                    if (code === 27) {
                        let j = i + 1;
                        if (j < text.length && text[j] === "[") {
                            j += 1;
                            while (j < text.length) {
                                const c = rlCharCodeAt(text, j);
                                j += 1;
                                if (c >= 0x40 && c <= 0x7e) break;
                            }
                            i = j;
                        } else {
                            i += 1;
                        }
                        continue;
                    }
                    if (code === 9) {
                        cols += tabSize - (cols % tabSize);
                        i += 1;
                        continue;
                    }
                    const wide = (code >= 0x1100 && code <= 0x115f)
                        || (code >= 0x2e80 && code <= 0xa4cf)
                        || (code >= 0xac00 && code <= 0xd7a3)
                        || (code >= 0xf900 && code <= 0xfaff)
                        || (code >= 0xfe30 && code <= 0xfe4f)
                        || (code >= 0xff00 && code <= 0xff60)
                        || (code >= 0xffe0 && code <= 0xffe6);
                    cols += wide ? 2 : 1;
                    i += 1;
                }
                const termCols = this.output && typeof this.output.columns === "number" && this.output.columns > 0
                    ? this.output.columns
                    : 0;
                if (termCols > 0) {
                    rows += mathFloor(cols / termCols);
                    cols = cols % termCols;
                }
                return { rows, cols };
            }

            close() {
                if (this.closed) return;
                if (!this._paused) {
                    this._paused = true;
                    const pauseInput = this._inputStream || this.input;
                    if (pauseInput && typeof pauseInput.pause === "function") {
                        try { pauseInput.pause(); } catch { /* best effort */ }
                    }
                    this.emit("pause");
                }
                this.closed = true;
                if (this.terminal) {
                    const rawInput = this._inputStream || this.input;
                    if (rawInput && typeof rawInput.setRawMode === "function") {
                        try { rawInput.setRawMode(false); } catch { /* best effort */ }
                    }
                    if (typeof rawInput.removeListener === "function") {
                        rawInput.removeListener("keypress", this._onKeypress);
                    }
                }
                if (this._abortSub) {
                    this._abortSub[Symbol.dispose]();
                    this._abortSub = null;
                }
                while (this._questionQueue.length > 0) {
                    const entry = rlArrayShift(this._questionQueue);
                    entry.abort();
                }
                const input = this._inputStream || this.input;
                if (input && typeof input.removeListener === "function") {
                    input.removeListener("data", this._onData);
                    input.removeListener("end", this._onEnd);
                    input.removeListener("error", this._onError);
                }
                this.emit("close");
            }

            [Symbol.dispose]() {
                this.close();
            }

            [Symbol.asyncIterator]() {
                if (this._lineIterator) return this._lineIterator;
                const iface = this;
                const queue = [];
                let queueHead = 0;
                const MAX_QUEUED_LINES = 4096;
                const HIGH_WATER = 64;
                const LOW_WATER = 16;
                const waiters = [];
                let detached = false;

                const queueCount = () => queue.length - queueHead;
                const queuePush = (line) => {
                    rlArrayPush(queue, line);
                };
                const queueShift = () => {
                    if (queueHead >= queue.length) return undefined;
                    const line = queue[queueHead];
                    queue[queueHead] = undefined;
                    queueHead += 1;
                    if (queueHead === queue.length) {
                        queue.length = 0;
                        queueHead = 0;
                    } else if (queueHead > 64 && queueHead * 2 >= queue.length) {
                        rlArraySplice(queue, 0, queueHead);
                        queueHead = 0;
                    }
                    return line;
                };
                const detach = () => {
                    if (detached) return;
                    detached = true;
                    queue.length = 0;
                    queueHead = 0;
                    waiters.length = 0;
                    iface.removeListener("line", onLine);
                    iface.removeListener("close", onClose);
                };
                const shiftWaiter = () => (waiters.length > 0 ? rlArrayShift(waiters) : null);
                const resolveAllWaitersDone = () => {
                    let waiter = shiftWaiter();
                    while (waiter !== null) {
                        waiter({ value: undefined, done: true });
                        waiter = shiftWaiter();
                    }
                };
                const onLine = (line) => {
                    if (detached) return;
                    const waiter = shiftWaiter();
                    if (waiter !== null) {
                        waiter({ value: line, done: false });
                        return;
                    }
                    if (queueCount() >= MAX_QUEUED_LINES) return;
                    queuePush(line);
                    if (queueCount() >= HIGH_WATER && !iface._paused && !iface.closed) {
                        iface.pause();
                    }
                };
                const onClose = () => {
                    resolveAllWaitersDone();
                };
                iface.on("line", onLine);
                iface.once("close", onClose);
                const iterator = {
                    next() {
                        if (queueCount() > 0) {
                            const line = queueShift();
                            if (iface._paused && !iface.closed && queueCount() < LOW_WATER) {
                                iface.resume();
                            }
                            return bootPromiseResolve({ value: line, done: false });
                        }
                        if (detached || iface.closed) {
                            return bootPromiseResolve({ value: undefined, done: true });
                        }
                        return new bootProtos.NativePromise((resolve) => {
                            rlArrayPush(waiters, resolve);
                        });
                    },
                    return(value) {
                        resolveAllWaitersDone();
                        detach();
                        return bootPromiseResolve({ value, done: true });
                    },
                    throw(err) {
                        resolveAllWaitersDone();
                        detach();
                        return bootPromiseReject(err);
                    },
                    [Symbol.asyncIterator]() {
                        return this;
                    },
                };
                this._lineIterator = iterator;
                return iterator;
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
                    try { err.cause = signal.reason; } catch { /* ignore */ }
                    return bootPromiseReject(err);
                }
                return new bootProtos.NativePromise((resolve, reject) => {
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
                            try { err.cause = signal.reason; } catch { /* ignore */ }
                            reject(err);
                        });
                    }
                    this.once("close", onClose);
                    try {
                        super.question(query, opts, (answer) => {
                            if (settled) return;
                            settled = true;
                            this.removeListener("close", onClose);
                            if (abortSub) abortSub[Symbol.dispose]();
                            resolve(answer);
                        });
                    } catch (questionErr) {
                        if (!settled) {
                            settled = true;
                            this.removeListener("close", onClose);
                            if (abortSub) abortSub[Symbol.dispose]();
                            reject(questionErr);
                        }
                    }
                });
            }
        }

        class ReadlineBatch {
            constructor(stream, options) {
                if (!stream || typeof stream.write !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "stream must be writable");
                }
                const opts = options && typeof options === "object" ? options : {};
                this._stream = stream;
                this._ops = [];
                this._autoCommit = Boolean(ownOpt(opts, "autoCommit"));
                this._commitScheduled = false;
            }

            _enqueue(sequence) {
                if (this._ops.length >= RL_MAX_BATCH_OPS) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "ReadlineBatch operation queue exceeds maximum size");
                }
                rlArrayPush(this._ops, sequence);
                if (this._autoCommit && !this._commitScheduled) {
                    this._commitScheduled = true;
                    scheduleMicrotask(() => {
                        this._commitScheduled = false;
                        bootPromiseThen(this.commit(), undefined, () => {});
                    });
                }
                return this;
            }

            clearLine(dir) {
                return this._enqueue(dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K");
            }

            clearScreenDown() {
                return this._enqueue("\x1b[0J");
            }

            cursorTo(x, y) {
                let row = y;
                if (typeof y === "function") row = undefined;
                if (typeof x !== "number" || bootNumberIsNaN(x)) {
                    throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "The \"x\" argument must not be NaN");
                }
                if (typeof row === "number" && bootNumberIsNaN(row)) {
                    throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "The \"y\" argument must not be NaN");
                }
                return this._enqueue(cursorToSequence(x, row));
            }

            moveCursor(dx, dy) {
                if ((typeof dx === "number" && bootNumberIsNaN(dx)) || (typeof dy === "number" && bootNumberIsNaN(dy))) {
                    throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "The \"dx\" argument must not be NaN");
                }
                return this._enqueue(moveCursorSequence(dx, dy));
            }

            rollback() {
                this._ops.length = 0;
                return this;
            }

            commit() {
                const ops = rlArraySplice(this._ops, 0);
                const joined = rlArrayJoin(ops, "");
                if (joined.length === 0) return bootPromiseResolve();
                return new bootProtos.NativePromise((resolve, reject) => {
                    let settled = false;
                    const done = (err) => {
                        if (settled) return;
                        settled = true;
                        if (err) reject(err);
                        else resolve(undefined);
                    };
                    try {
                        const ret = this._stream.write(joined, done);
                        if (ret && typeof ret.then === "function") {
                            bootPromiseThen(bootPromiseResolve(ret), () => done(), done);
                        }
                    } catch (err) {
                        done(err);
                    }
                });
            }
        }

        readlinePromisesMod = {
            Interface: PromisesInterface,
            Readline: ReadlineBatch,
            createInterface(inputOrOpts, output, completer, terminal) {
                return new PromisesInterface(inputOrOpts, output, completer, terminal);
            },
        };

        readlineMod = {
            Interface: ReadlineInterface,
            clearLine: clearLineFn,
            clearScreenDown: clearScreenDownFn,
            createInterface(inputOrOpts, output, completer, terminal) {
                return new ReadlineInterface(inputOrOpts, output, completer, terminal);
            },
            cursorTo: cursorToFn,
            emitKeypressEvents: emitKeypressEventsFn,
            moveCursor: moveCursorFn,
            promises: (typeof isBuiltinBlocked === "function" && isBuiltinBlocked("node:readline/promises"))
                ? undefined
                : readlinePromisesMod,
        };
    }
