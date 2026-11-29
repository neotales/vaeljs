    // -------------------------------------------------------------------------
    // node:tty (Shared: V8 & Lite; ReadStream & WriteStream V8-only)
    // -------------------------------------------------------------------------
    function ttyIsatty(fd) {
        if (typeof fd !== "number" || !numberIsInteger(fd) || fd < 0) {
            return false;
        }
        return Boolean(host.ttyIsatty(fd));
    }

    const ttyFields = {
        isatty: ttyIsatty,
    };

    if (isV8 && netMod !== null) {
        class ReadStream extends netMod.Socket {
            constructor(fd, options) {
                super(options);
                this.fd = fd;
                this.isRaw = false;
                this.isTTY = ttyIsatty(fd);
            }

            setRawMode(mode) {
                const next = Boolean(mode);
                if (typeof host.ttySetRawMode === "function") {
                    host.ttySetRawMode(this.fd, next);
                }
                this.isRaw = next;
                return this;
            }
        }

        function computeTtyColorDepth(isTty, envArg) {
            const env = envArg && typeof envArg === "object" ? envArg : processMod.env;
            if (env.NO_COLOR !== undefined && env.NO_COLOR !== "") {
                return 1;
            }
            if (env.FORCE_COLOR !== undefined) {
                const fc = String(env.FORCE_COLOR).trim();
                if (fc === "0" || fc === "false") return 1;
                if (fc === "2") return 8;
                if (fc === "3") return 24;
                if (fc === "1" || fc === "true" || fc === "") return 4;
            }
            if (!isTty) return 1;
            const colorterm = String(env.COLORTERM || "").toLowerCase();
            if (colorterm === "truecolor" || colorterm === "24bit") return 24;
            const term = String(env.TERM || "").toLowerCase();
            if (term.includes("256color")) return 8;
            if (term === "dumb") return 1;
            return 4;
        }

        class WriteStream extends netMod.Socket {
            constructor(fd) {
                super();
                this.fd = fd;
                this.isTTY = ttyIsatty(fd);
                const winSize = typeof host.ttyWindowSize === "function" ? host.ttyWindowSize(fd) : null;
                this.columns = arrayIsArray(winSize) && numberIsInteger(winSize[0]) && winSize[0] > 0
                    ? winSize[0]
                    : 80;
                this.rows = arrayIsArray(winSize) && numberIsInteger(winSize[1]) && winSize[1] > 0
                    ? winSize[1]
                    : 24;
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                if (this.fd === 1) {
                    host.processWriteStdout(bytes);
                    if (callback) callback();
                } else if (this.fd === 2) {
                    host.processWriteStderr(bytes);
                    if (callback) callback();
                } else {
                    const err = makeNodeError(
                        makeError,
                        "ERR_UNSUPPORTED",
                        `tty.WriteStream is only supported for fd 1 and fd 2 (got ${this.fd})`,
                    );
                    if (callback) callback(err);
                }
            }

            getWindowSize() {
                if (typeof host.ttyWindowSize === "function") {
                    const winSize = host.ttyWindowSize(this.fd);
                    if (arrayIsArray(winSize) && numberIsInteger(winSize[0]) && numberIsInteger(winSize[1])) {
                        this.columns = winSize[0];
                        this.rows = winSize[1];
                    }
                }
                return [this.columns, this.rows];
            }

            getColorDepth(env) {
                return computeTtyColorDepth(this.isTTY, env);
            }

            hasColors(countOrEnv, maybeEnv) {
                let count = 16;
                let env = maybeEnv;
                if (typeof countOrEnv === "object" && countOrEnv !== null) {
                    env = countOrEnv;
                } else if (countOrEnv !== undefined) {
                    count = Number(countOrEnv);
                }
                if (!numberIsFinite(count) || count < 2) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "count must be >= 2");
                }
                return 2 ** this.getColorDepth(env) >= count;
            }

            clearLine(dir, callback) {
                const seq = dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K";
                return this.write(seq, callback);
            }

            clearScreenDown(callback) {
                return this.write("\x1b[0J", callback);
            }

            cursorTo(x, y, callback) {
                let cb = callback;
                let row = y;
                if (typeof y === "function") {
                    cb = y;
                    row = undefined;
                }
                const col = typeof x === "number" && numberIsFinite(x) ? mathTrunc(x) + 1 : 1;
                const seq = typeof row === "number" && numberIsFinite(row)
                    ? `\x1b[${mathTrunc(row) + 1};${col}H`
                    : `\x1b[${col}G`;
                return this.write(seq, cb);
            }

            moveCursor(dx, dy, callback) {
                let seq = "";
                if (typeof dx === "number" && numberIsFinite(dx) && dx !== 0) {
                    seq += dx > 0 ? `\x1b[${mathTrunc(dx)}C` : `\x1b[${mathTrunc(-dx)}D`;
                }
                if (typeof dy === "number" && numberIsFinite(dy) && dy !== 0) {
                    seq += dy > 0 ? `\x1b[${mathTrunc(dy)}B` : `\x1b[${mathTrunc(-dy)}A`;
                }
                if (seq.length > 0) {
                    return this.write(seq, callback);
                }
                if (typeof callback === "function") scheduleMicrotask(callback);
                return true;
            }
        }

        ttyFields.ReadStream = ReadStream;
        ttyFields.WriteStream = WriteStream;
    }

    const ttyMod = Object.freeze(ttyFields);
