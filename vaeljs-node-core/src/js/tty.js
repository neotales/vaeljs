    // -------------------------------------------------------------------------
    // node:tty (Shared: V8 & Lite; ReadStream V8-only)
    // -------------------------------------------------------------------------
    function ttyIsatty(fd) {
        // Real FD bounds (NTTY-01): never forward out-of-range numbers to
        // a narrower host conversion, where they could wrap onto stdio.
        if (typeof fd !== "number" || !numberIsInteger(fd) || fd < 0 || fd > 2147483647) {
            return false;
        }
        return Boolean(host.ttyIsatty(fd));
    }

    function validateTtyFd(fd) {
        if (typeof fd !== "number" || !numberIsInteger(fd) || fd < 0 || fd > 2147483647) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_FD",
                `"fd" must be a positive integer: ${stringCoerce(fd)}`,
            );
        }
        return fd;
    }

    function assertTtyFd(fd) {
        if (!ttyIsatty(fd)) {
            throw makeNodeError(
                makeError,
                "ERR_TTY_INIT_FAILED",
                "TTY initialization failed: fd is not a terminal",
            );
        }
    }

    // Brand-check storage (SEC-C1): the validated FD from construction is
    // kept in private WeakMaps; prototype methods never trust the mutable
    // public `this.fd`, so `ReadStream.prototype._read.call({ fd: 1 })`
    // and friends fail closed instead of touching host descriptors.
    const ttyReadMeta = new makeWeakMap();
    const ttyWriteMeta = new makeWeakMap();
    function ttyBrandError() {
        return makeNodeError(
            makeTypeError,
            "ERR_INVALID_THIS",
            "tty stream method called on incompatible receiver",
        );
    }
    // Private meta is `{ fd, isRaw }`: the public `isRaw` property merely
    // mirrors the private flag, and `setRawMode`/`"close"` teardown gate on
    // the private flag so guest mutation of `this.isRaw` cannot forge or
    // suppress a host lease transition (SEC-H1).
    function ttyReadMetaOf(self) {
        const meta = weakMapGet(ttyReadMeta, self);
        if (meta === undefined) throw ttyBrandError();
        return meta;
    }
    function ttyReadFdOf(self) {
        return ttyReadMetaOf(self).fd;
    }
    function ttyWriteFdOf(self) {
        const fd = weakMapGet(ttyWriteMeta, self);
        if (fd === undefined) throw ttyBrandError();
        return fd;
    }

    const ttyFields = {
        isatty: ttyIsatty,
    };

    const ttyNetSocket = isV8 && netMod !== null && netMod !== undefined && typeof netMod.Socket === "function"
        ? netMod.Socket
        : null;
    const ttyReadBase = ttyNetSocket !== null
        ? ttyNetSocket
        : (typeof Readable === "function" ? Readable : null);

    if (ttyReadBase !== null) {
        class ReadStreamImpl extends ttyReadBase {
            constructor(fd, options) {
                validateTtyFd(fd);
                super(options);
                assertTtyFd(fd);
                this.fd = fd;
                weakMapSet(ttyReadMeta, this, { fd, isRaw: false });
                this.isTTY = true;
                this.isRaw = false;
                this.rawMode = false;
                this._ttyReadPending = false;
                this._ttyRetryTimer = null;
                if (typeof this.on === "function") {
                    this.on("close", () => {
                        if (this._ttyRetryTimer !== null
                            && typeof timersMod !== "undefined" && timersMod
                            && typeof timersMod.clearInterval === "function") {
                            try { timersMod.clearInterval(this._ttyRetryTimer); } catch { /* already cleared */ }
                            this._ttyRetryTimer = null;
                        }
                        const meta = weakMapGet(ttyReadMeta, this);
                        if (meta !== undefined && meta.isRaw && typeof host.ttySetRawMode === "function") {
                            try {
                                host.ttySetRawMode(meta.fd, false);
                            } catch { /* restore is best-effort */ }
                            meta.isRaw = false;
                            this.isRaw = false;
                            this.rawMode = false;
                        }
                    });
                }
            }

            _read(size) {
                const fd = ttyReadFdOf(this);
                if (this.destroyed) return;
                if (typeof host.ttyRead === "function") {
                    let chunk = null;
                    try {
                        chunk = host.ttyRead(fd, size || 65536);
                    } catch {
                        chunk = null;
                    }
                    if (chunk !== null && chunk !== undefined) {
                        if (this._ttyRetryTimer !== null
                            && typeof timersMod !== "undefined" && timersMod
                            && typeof timersMod.clearInterval === "function") {
                            try { timersMod.clearInterval(this._ttyRetryTimer); } catch { /* already cleared */ }
                            this._ttyRetryTimer = null;
                        }
                        this.push(chunk.length === 0 ? null : chunk);
                        return;
                    }
                }
                if (this._ttyRetryTimer === null
                    && typeof timersMod !== "undefined" && timersMod
                    && typeof timersMod.setInterval === "function") {
                    this._ttyRetryTimer = timersMod.setInterval(() => {
                        if (this.destroyed || this.readableFlowing === false) {
                            if (this._ttyRetryTimer !== null) {
                                try { timersMod.clearInterval(this._ttyRetryTimer); } catch { /* already cleared */ }
                                this._ttyRetryTimer = null;
                            }
                            return;
                        }
                        try {
                            this._read(size);
                        } catch { /* retry failures surface on the next read */ }
                    }, 5);
                }
            }

            setRawMode(mode) {
                const meta = ttyReadMetaOf(this);
                const fd = meta.fd;
                let next;
                if (mode === "raw" || mode === "io") {
                    next = true;
                } else if (typeof mode === "string") {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_INVALID_ARG_VALUE",
                        `The argument 'mode' must be a boolean, 'raw', or 'io'. Received '${mode}'`,
                    );
                } else {
                    next = Boolean(mode);
                }
                // Idempotent (Node parity + REV-4): asking for the state
                // already in effect — notably setRawMode(false) when raw
                // mode was never enabled or was already restored — is a
                // no-op success and must not acquire/release a host lease.
                if (next === Boolean(meta.isRaw)) {
                    this.rawMode = next ? (mode === "io" ? "io" : "raw") : false;
                    return this;
                }
                if (typeof host.ttySetRawMode !== "function") {
                    throw makeNodeError(
                        makeError,
                        "ERR_TTY_INIT_FAILED",
                        "TTY initialization failed: raw mode is not available",
                    );
                }
                let ok = false;
                try {
                    ok = host.ttySetRawMode(fd, next) !== false;
                } catch {
                    ok = false;
                }
                if (!ok) {
                    throw makeNodeError(
                        makeError,
                        "ERR_TTY_INIT_FAILED",
                        "TTY initialization failed: setting raw mode failed",
                    );
                }
                meta.isRaw = next;
                this.isRaw = next;
                this.rawMode = next ? (mode === "io" ? "io" : "raw") : false;
                return this;
            }
        }
        function ReadStream(fd, options) {
            if (!new.target) return new ReadStreamImpl(fd, options);
            if (new.target === ReadStream) return new ReadStreamImpl(fd, options);
            return reflectConstruct(ReadStreamImpl, [fd, options], new.target);
        }
        ReadStream.prototype = ReadStreamImpl.prototype;
        objectSetPrototypeOf(ReadStream, ReadStreamImpl);
        ttyFields.ReadStream = ReadStream;
    }

    // Keep V8's Socket inheritance; Lite only needs Writable for stdio.
    // When `node:net` is blocked the base falls back to the stream module
    // (NTTY-02) instead of dereferencing a blocked dependency.
    {
        const Base = ttyNetSocket !== null ? ttyNetSocket : Writable;
        class WriteStreamImpl extends Base {
            constructor(fd) {
                validateTtyFd(fd);
                super();
                assertTtyFd(fd);
                this.fd = fd;
                weakMapSet(ttyWriteMeta, this, fd);
                this.isTTY = true;
                // Explicit WriteStreams join the live resize set so they
                // receive SIGWINCH-driven "resize" events (REV-3).
                applyTtyWriteStreamSurface(this, fd, true);
            }

            _write(chunk, encoding, callback) {
                const fd = ttyWriteFdOf(this);
                const bytes = toBytes(chunk, encoding || "utf8");
                if (fd === 1) {
                    host.processWriteStdout(bytes);
                    if (callback) callback();
                } else if (fd === 2) {
                    host.processWriteStderr(bytes);
                    if (callback) callback();
                } else if (typeof host.ttyWrite === "function") {
                    try {
                        host.ttyWrite(fd, bytes);
                        if (callback) callback();
                    } catch (err) {
                        if (callback) callback(err);
                    }
                } else {
                    const err = makeNodeError(
                        makeError,
                        "ERR_UNSUPPORTED",
                        `tty.WriteStream is only supported for fd 1 and fd 2 (got ${fd})`,
                    );
                    if (callback) callback(err);
                }
            }

            getWindowSize() {
                const fd = ttyWriteFdOf(this);
                if (typeof host.ttyWindowSize === "function") {
                    const winSize = host.ttyWindowSize(fd);
                    if (arrayIsArray(winSize) && numberIsInteger(winSize[0]) && numberIsInteger(winSize[1])) {
                        this.columns = winSize[0];
                        this.rows = winSize[1];
                    }
                }
                return [this.columns, this.rows];
            }

            _refreshSize() {
                ttyWriteFdOf(this);
                const prevColumns = this.columns;
                const prevRows = this.rows;
                this.getWindowSize();
                if ((this.columns !== prevColumns || this.rows !== prevRows)
                    && typeof this.emit === "function") {
                    this.emit("resize");
                }
            }

            getColorDepth(env) {
                return computeTtyColorDepth(this.isTTY, env);
            }

            hasColors(countOrEnv, maybeEnv) {
                return reflectApplyIntrinsic(ttyHasColors, this, [countOrEnv, maybeEnv]);
            }

            clearLine(dir, callback) {
                return ttyWriteClearLine(this, dir, callback);
            }

            clearScreenDown(callback) {
                return ttyWriteClearScreenDown(this, callback);
            }

            cursorTo(x, y, callback) {
                return ttyWriteCursorTo(this, x, y, callback);
            }

            moveCursor(dx, dy, callback) {
                return ttyWriteMoveCursor(this, dx, dy, callback);
            }
        }
        function WriteStream(fd) {
            if (!new.target) return new WriteStreamImpl(fd);
            if (new.target === WriteStream) return new WriteStreamImpl(fd);
            return reflectConstruct(WriteStreamImpl, [fd], new.target);
        }
        WriteStream.prototype = WriteStreamImpl.prototype;
        objectSetPrototypeOf(WriteStream, WriteStreamImpl);
        ttyFields.WriteStream = WriteStream;
    }

    const ttyMod = Object.freeze(ttyFields);
