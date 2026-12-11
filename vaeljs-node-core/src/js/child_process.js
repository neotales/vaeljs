    // -------------------------------------------------------------------------
    // node:child_process streaming spawn
    //
    // Assembled after EventEmitter, Readable, and Writable exist. `.kill()` is
    // SIGKILL on Unix (Child::kill). Piped stdout/stderr are capped at
    // maxBuffer (default 10 MiB, hard max 64 MiB). inherit is uncapped.
    // -------------------------------------------------------------------------
    function emitChildError(child, code, message) {
        if (child._errorEmitted) return;
        child._errorEmitted = true;
        const err = new makeError(message);
        defineDataProp(err, "code", code);
        scheduleMicrotask(() => child.emit("error", err));
    }

    function maybeCloseChild(child) {
        if (child._closed || !child._exited || !child._stdoutDone || !child._stderrDone) return;
        child._closed = true;
        const code = child.exitCode;
        const signal = child.signalCode;
        scheduleMicrotask(() => {
            child.emit("close", code, signal);
            if (typeof host.childRelease === "function" && child._id !== undefined) {
                host.childRelease(child._id);
            }
        });
    }

    function markChildStreamDone(child, which) {
        if (which === 1) child._stdoutDone = true;
        else if (which === 2) child._stderrDone = true;
        maybeCloseChild(child);
    }

    function startChildPipeReader(child, stream, which) {
        let pulling = false;
        const pull = () => {
            if (child._id === undefined || stream._childEnded) return;
            pulling = true;
            const pending = host.childRead(child._id, which);
            const finish = (res) => {
                pulling = false;
                if (stream._childEnded) return;
                if (res && res.overflow) {
                    stream._childEnded = true;
                    emitChildError(
                        child,
                        "ERR_CHILD_PROCESS_STDIO_MAXBUFFER",
                        "child stdio exceeded maxBuffer",
                    );
                    stream.push(null);
                    markChildStreamDone(child, which);
                    return;
                }
                const chunk = res && res.chunk !== undefined && res.chunk !== null ? res.chunk : null;
                if (chunk === null) {
                    stream._childEnded = true;
                    stream.push(null);
                    markChildStreamDone(child, which);
                    return;
                }
                const buf = toBuffer(chunk);
                const more = stream.push(buf);
                if (more !== false && !stream._childEnded) pull();
            };
            if (pending && typeof pending.then === "function") {
                pending.then(finish, (err) => {
                    pulling = false;
                    stream._childEnded = true;
                    emitChildError(child, err && err.code ? err.code : "EIO", err && err.message ? err.message : "child stdio read failed");
                    stream.push(null);
                    markChildStreamDone(child, which);
                });
            } else {
                finish(pending);
            }
        };
        stream._read = () => {
            if (!pulling && !stream._childEnded) pull();
        };
        pull();
    }

    class ChildStdin extends Writable {
        constructor(child) {
            super();
            this._child = child;
        }

        _write(chunk, encoding, cb) {
            const child = this._child;
            if (child._id === undefined) {
                cb(makeNodeError(makeError, "EPIPE", "child stdin is closed"));
                return;
            }
            let bytes;
            try {
                bytes = typeof chunk === "string" ? toBytes(chunk, encoding || "utf8") : toBytes(chunk, "utf8");
            } catch (err) {
                cb(err);
                return;
            }
            const pending = host.childStdinWrite(child._id, bytes);
            if (pending && typeof pending.then === "function") pending.then(() => cb(), cb);
            else cb();
        }

        _final(cb) {
            const child = this._child;
            if (child._id === undefined || typeof host.childStdinClose !== "function") {
                cb();
                return;
            }
            const pending = host.childStdinClose(child._id);
            if (pending && typeof pending.then === "function") pending.then(() => cb(), cb);
            else cb();
        }
    }

    class ChildProcess extends EventEmitter {
        constructor(file, args) {
            super();
            this.pid = undefined;
            this.stdin = null;
            this.stdout = null;
            this.stderr = null;
            this.stdio = [null, null, null];
            this.killed = false;
            this.exitCode = null;
            this.signalCode = null;
            this.spawnfile = file;
            this.spawnargs = [file].concat(args);
            this._id = undefined;
            this._exited = false;
            this._stdoutDone = true;
            this._stderrDone = true;
            this._closed = false;
            this._errorEmitted = false;
            this._spawned = false;
        }

        kill(_signal) {
            if (this._id === undefined || typeof host.childKill !== "function") return false;
            const ok = host.childKill(this._id) !== false;
            if (ok) this.killed = true;
            return ok;
        }

        ref() {
            if (this._id !== undefined && typeof host.childRef === "function") host.childRef(this._id);
        }

        unref() {
            if (this._id !== undefined && typeof host.childUnref === "function") host.childUnref(this._id);
        }
    }

    function wireChildStdio(child, stdio) {
        if (stdio[0] === "pipe") {
            child.stdin = new ChildStdin(child);
        }
        if (stdio[1] === "pipe") {
            child._stdoutDone = false;
            child.stdout = new Readable();
            startChildPipeReader(child, child.stdout, 1);
        }
        if (stdio[2] === "pipe") {
            child._stderrDone = false;
            child.stderr = new Readable();
            startChildPipeReader(child, child.stderr, 2);
        }
        child.stdio = [child.stdin, child.stdout, child.stderr];
    }

    function watchChildExit(child) {
        const pending = host.childWait(child._id);
        const finish = (res) => {
            child.exitCode = res && res.status !== undefined && res.status !== null ? res.status : null;
            child.signalCode = res && res.signal !== undefined && res.signal !== null ? res.signal : null;
            child._exited = true;
            if (res && res.errorCode) {
                emitChildError(child, res.errorCode, res.errorMessage || "child process failed");
            }
            child.emit("exit", child.exitCode, child.signalCode);
            maybeCloseChild(child);
        };
        if (pending && typeof pending.then === "function") {
            pending.then(finish, (err) => {
                child._exited = true;
                emitChildError(child, err && err.code ? err.code : "EIO", err && err.message ? err.message : "child wait failed");
                child.emit("exit", child.exitCode, child.signalCode);
                maybeCloseChild(child);
            });
        } else {
            finish(pending);
        }
    }

    function spawn(command, argsOrOpts, maybeOpts) {
        if (typeof host.childSpawn !== "function") {
            unsupportedChild("spawn is not available on this platform");
        }
        const parsed = parseChildArgs(command, argsOrOpts, maybeOpts);
        const child = new ChildProcess(parsed.command, parsed.args);
        let handle;
        try {
            handle = host.childSpawn(parsed.command, parsed.args, parsed.nativeOpts);
        } catch (err) {
            scheduleMicrotask(() => child.emit("error", err));
            return child;
        }
        if (!handle || handle.errorCode) {
            const code = handle && handle.errorCode ? handle.errorCode : "ENOENT";
            const message = handle && handle.errorMessage ? handle.errorMessage : "spawn failed";
            scheduleMicrotask(() => {
                if (child._errorEmitted) return;
                child._errorEmitted = true;
                const err = new makeError(message);
                defineDataProp(err, "code", code);
                child.emit("error", err);
            });
            return child;
        }
        child.pid = handle.pid;
        child._id = handle.id;
        child._spawned = true;
        wireChildStdio(child, parsed.stdio);
        scheduleMicrotask(() => child.emit("spawn"));
        watchChildExit(child);
        return child;
    }

    function exec(command, optsOrCb, maybeCb) {
        let options = optsOrCb;
        let callback = maybeCb;
        if (typeof optsOrCb === "function") {
            callback = optsOrCb;
            options = undefined;
        }
        if (callback !== undefined && typeof callback !== "function") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "callback" argument must be of type function.${formatArgTypeReceived(callback)}`,
            );
        }
        validateExecOptions(command, options);
        unsupportedChild("shell execution is disabled in vaeljs");
    }

    childProcessMod.exec = exec;
    childProcessMod.spawn = spawn;
    childProcessMod.ChildProcess = ChildProcess;
    Object.freeze(childProcessMod);
