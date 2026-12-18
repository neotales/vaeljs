    // -------------------------------------------------------------------------
    // node:child_process streaming spawn
    //
    // Assembled after EventEmitter, Readable, and Writable exist. `.kill()` is
    // SIGKILL on Unix (Child::kill). Piped stdout/stderr are capped at
    // maxBuffer (default 10 MiB, hard max 64 MiB). inherit is uncapped.
    // -------------------------------------------------------------------------

    // NCP-04: native child handles live in a module-private WeakMap, never
    // in a writable public `_id` field guest code can forge to hijack
    // another child's stdio.
    const childHandleIds = new makeWeakMap();
    // R5-H1: ALL internal lifecycle/drain state lives in module-private
    // WeakMaps, never in writable public properties guest code can
    // spoof (`c._exited = true; c._drainCapBytes = 0;
    // c.stdout._childDrain = true` must not close/release a live child
    // or bypass the native 256-slot cap).
    const childPrivateState = new makeWeakMap();
    const streamPrivateState = new makeWeakMap();
    function getChildState(child) {
        let state = weakMapGet(childPrivateState, child);
        if (!state) {
            state = {
                exited: false,
                stdoutDone: true,
                stderrDone: true,
                closed: false,
                errorEmitted: false,
                spawned: false,
                abortSub: null,
                drainCapBytes: 10485760,
                stdoutStream: null,
                stderrStream: null,
            };
            weakMapSet(childPrivateState, child, state);
        }
        return state;
    }
    function getStreamState(stream) {
        let state = weakMapGet(streamPrivateState, stream);
        if (!state) {
            state = { ended: false, drain: false, drainBytes: 0, pull: null, child: undefined };
            weakMapSet(streamPrivateState, stream, state);
        }
        return state;
    }
    // SEC-M3: captured at factory time so guest `Symbol.dispose` /
    // `Array.prototype` replacement cannot hijack disposal or arg lists.
    const childDisposeSymbol = bootProtos.NativeSymbol.dispose;
    function makeSpawnArgs(command, args) {
        const out = [command];
        for (let i = 0; i < args.length; i++) {
            // R3-L2: defineDataProp so a polluted Array.prototype setter
            // cannot intercept indexed writes.
            defineDataProp(out, i + 1, args[i]);
        }
        return out;
    }
    // R3-M1: disposing the abort subscription must never block the
    // critical teardown around it (kill / slot release).
    function disposeChildAbortSub(child) {
        const state = getChildState(child);
        const sub = state.abortSub;
        if (!sub) return;
        state.abortSub = null;
        try {
            sub[childDisposeSymbol]();
        } catch {
            // Ignore: callers run kill()/releaseChildSlot() regardless.
        }
    }
    function getChildId(child) {
        return weakMapGet(childHandleIds, child);
    }
    function setChildId(child, id) {
        weakMapSet(childHandleIds, child, id);
    }

    function releaseChildSlot(child) {
        const id = getChildId(child);
        if (id === undefined) return;
        setChildId(child, undefined);
        if (typeof host.childRelease === "function") {
            host.childRelease(id);
        }
    }

    function makeChildAbortError(signal) {
        const err = new makeError("The operation was aborted");
        err.name = "AbortError";
        defineDataProp(err, "code", "ABORT_ERR");
        const reason = signal ? signal.reason : undefined;
        if (reason !== undefined) {
            objectDefineProperty(err, "cause", {
                __proto__: null,
                value: reason,
                writable: true,
                enumerable: false,
                configurable: true,
            });
        }
        return err;
    }

    function emitChildError(child, code, message) {
        const state = getChildState(child);
        if (state.errorEmitted) return;
        state.errorEmitted = true;
        const err = new makeError(message);
        defineDataProp(err, "code", code);
        scheduleMicrotask(() => child.emit("error", err));
    }

    function maybeCloseChild(child) {
        const state = getChildState(child);
        if (state.closed || !state.exited || !state.stdoutDone || !state.stderrDone) return;
        state.closed = true;
        const code = child.exitCode;
        const signal = child.signalCode;
        scheduleMicrotask(() => {
            // NCP-13: release the native slot in `finally` so a throwing
            // `close` listener cannot leak one of the 256 child slots.
            try {
                child.emit("close", code, signal);
            } finally {
                disposeChildAbortSub(child);
                releaseChildSlot(child);
            }
        });
    }

    function markChildStreamDone(child, which) {
        const state = getChildState(child);
        if (which === 1) state.stdoutDone = true;
        else if (which === 2) state.stderrDone = true;
        maybeCloseChild(child);
    }

    // NCP-18: a spawn failure emits `error` and then `close` (Node's
    // `emitErrorCloseNT`), so `once(child, "close")` never hangs.
    function failSpawnChild(child, err) {
        const state = getChildState(child);
        state.exited = true;
        scheduleMicrotask(() => {
            try {
                if (!state.errorEmitted) {
                    state.errorEmitted = true;
                    child.emit("error", err);
                }
            } finally {
                state.closed = true;
                disposeChildAbortSub(child);
                releaseChildSlot(child);
                child.emit("close", null, null);
            }
        });
    }

    function startChildPipeReader(child, stream, which) {
        // R5-H1: drain/ended state is private (`streamPrivateState`) —
        // guest writes to `stream._childDrain`/`_childEnded` are inert.
        const streamState = getStreamState(stream);
        let pulling = false;
        const pull = () => {
            const id = getChildId(child);
            // R3-H2: a synchronous 'data' listener calling `stream.read()`
            // during `stream.push(chunk)` must not re-enter `pull()`
            // while a read is already in flight (2^N amplification).
            if (pulling || id === undefined || streamState.ended) return;
            pulling = true;
            const pending = host.childRead(id, which);
            const finish = (res) => {
                pulling = false;
                if (streamState.ended) return;
                if (res && res.overflow) {
                    streamState.ended = true;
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
                    streamState.ended = true;
                    stream.push(null);
                    markChildStreamDone(child, which);
                    return;
                }
                const buf = toBuffer(chunk);
                // SEC-H4.1 (post-exit JS heap drain): once the child has
                // exited and the stream is being force-drained, cap the
                // total bytes pushed into the unread JS Readable at the
                // child's maxBuffer. Past the cap, stop pulling and end
                // the stream — remaining native pipe bytes are discarded
                // natively instead of buffered into the JS heap.
                if (streamState.drain) {
                    streamState.drainBytes += buf.length;
                    const drainCap = getChildState(child).drainCapBytes === undefined ? 10485760 : getChildState(child).drainCapBytes;
                    if (streamState.drainBytes > drainCap) {
                        streamState.ended = true;
                        stream.push(null);
                        markChildStreamDone(child, which);
                        return;
                    }
                }
                const more = stream.push(buf);
                // NCP-09: after exit, ignore backpressure and drain the
                // native pipe to EOF so `end`/`close` fire (and the native
                // slot is released) even when the consumer never reads.
                // R3-H2: if a synchronous 'data' listener re-entered via
                // `read()` above, `pulling` is already true and that
                // nested pull owns the next read — do not pull again.
                if (!pulling && (more !== false || streamState.drain) && !streamState.ended) pull();
            };
            if (pending && typeof pending.then === "function") {
                bootPromiseThen(pending, finish, (err) => {
                    pulling = false;
                    streamState.ended = true;
                    emitChildError(child, err && err.code ? err.code : "EIO", err && err.message ? err.message : "child stdio read failed");
                    stream.push(null);
                    markChildStreamDone(child, which);
                });
            } else {
                finish(pending);
            }
        };
        stream._read = () => {
            if (!pulling && !streamState.ended) pull();
        };
        streamState.pull = () => {
            streamState.drain = true;
            if (!pulling && !streamState.ended) pull();
        };
        pull();
    }

    function drainChildStreamsAfterExit(child) {
        // R5-H1: drain the streams captured at wiring time via private
        // state, never a guest-replaceable `stream._childPull` field.
        const state = getChildState(child);
        // R6: direct explicit calls — no array literal / Symbol.iterator
        // protocol that guest-poisoned `Array.prototype[Symbol.iterator]`
        // could throw on or silently empty, wedging post-exit draining.
        if (state.stdoutStream) {
            const stdoutState = weakMapGet(streamPrivateState, state.stdoutStream);
            if (stdoutState && typeof stdoutState.pull === "function") stdoutState.pull();
        }
        if (state.stderrStream) {
            const stderrState = weakMapGet(streamPrivateState, state.stderrStream);
            if (stderrState && typeof stderrState.pull === "function") stderrState.pull();
        }
    }

    class ChildStdin extends Writable {
        constructor(child) {
            super();
            // R5-H1: the owning child is private state, not a writable
            // field guest code can forge to write to another child's stdin.
            getStreamState(this).child = child;
        }

        _write(chunk, encoding, cb) {
            const child = getStreamState(this).child;
            const id = getChildId(child);
            if (id === undefined) {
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
            const pending = host.childStdinWrite(id, bytes);
            if (pending && typeof pending.then === "function") {
                bootPromiseThen(
                    pending,
                    () => reflectApplyIntrinsic(cb, undefined, []),
                    (err) => reflectApplyIntrinsic(cb, undefined, [err]),
                );
            } else cb();
        }

        _final(cb) {
            const child = getStreamState(this).child;
            const id = getChildId(child);
            if (id === undefined || typeof host.childStdinClose !== "function") {
                cb();
                return;
            }
            const pending = host.childStdinClose(id);
            if (pending && typeof pending.then === "function") {
                bootPromiseThen(
                    pending,
                    () => reflectApplyIntrinsic(cb, undefined, []),
                    (err) => reflectApplyIntrinsic(cb, undefined, [err]),
                );
            } else cb();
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
            this.spawnargs = makeSpawnArgs(file, args);
            // R5-H1: lifecycle flags live only in `childPrivateState`
            // (see `getChildState`); no public `_exited`/`_closed`/...
            // fields exist for guest code to spoof.
            getChildState(this);
        }

        kill(_signal) {
            const id = getChildId(this);
            if (id === undefined || typeof host.childKill !== "function") return false;
            const ok = host.childKill(id) !== false;
            if (ok) this.killed = true;
            return ok;
        }

        ref() {
            const id = getChildId(this);
            if (id !== undefined && typeof host.childRef === "function") host.childRef(id);
        }

        unref() {
            const id = getChildId(this);
            if (id !== undefined && typeof host.childUnref === "function") host.childUnref(id);
        }

        send() {
            unsupportedChild("IPC (child.send) is not supported in vaeljs");
        }
    }

    function wireChildStdio(child, stdio) {
        const state = getChildState(child);
        if (stdio[0] === "pipe") {
            child.stdin = new ChildStdin(child);
        }
        if (stdio[1] === "pipe") {
            state.stdoutDone = false;
            child.stdout = new Readable();
            state.stdoutStream = child.stdout;
            startChildPipeReader(child, child.stdout, 1);
        }
        if (stdio[2] === "pipe") {
            state.stderrDone = false;
            child.stderr = new Readable();
            state.stderrStream = child.stderr;
            startChildPipeReader(child, child.stderr, 2);
        }
        child.stdio = [child.stdin, child.stdout, child.stderr];
    }

    function watchChildExit(child) {
        const pending = host.childWait(getChildId(child));
        const finish = (res) => {
            child.exitCode = res && res.status !== undefined && res.status !== null ? res.status : null;
            child.signalCode = res && res.signal !== undefined && res.signal !== null ? res.signal : null;
            getChildState(child).exited = true;
            if (res && res.errorCode) {
                emitChildError(child, res.errorCode, res.errorMessage || "child process failed");
            }
            try {
                child.emit("exit", child.exitCode, child.signalCode);
            } finally {
                // NCP-09: drain piped stdio to EOF right after exit so
                // `close` (and slot release in `maybeCloseChild`) cannot
                // hang on an unconsumed stream.
                drainChildStreamsAfterExit(child);
                maybeCloseChild(child);
            }
        };
        if (pending && typeof pending.then === "function") {
            bootPromiseThen(pending, finish, (err) => {
                getChildState(child).exited = true;
                emitChildError(child, err && err.code ? err.code : "EIO", err && err.message ? err.message : "child wait failed");
                try {
                    child.emit("exit", child.exitCode, child.signalCode);
                } finally {
                    drainChildStreamsAfterExit(child);
                    maybeCloseChild(child);
                }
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
        // NCP-03: `signal` is honoured by async `spawn` (Node throws
        // synchronously for a non-AbortSignal shape).
        const signal = parsed.signal;
        if (signal !== undefined
            && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "signal" argument must be an instance of AbortSignal.${formatArgTypeReceived(signal)}`,
            );
        }
        const child = new ChildProcess(parsed.command, parsed.args);
        if (signal && signal.aborted) {
            failSpawnChild(child, makeChildAbortError(signal));
            return child;
        }
        let handle;
        try {
            handle = host.childSpawn(parsed.command, parsed.args, parsed.nativeOpts);
        } catch (err) {
            if (err !== null && typeof err === "object") {
                if (!hasOwn(err, "syscall")) defineDataProp(err, "syscall", `spawn ${parsed.command}`);
                if (!hasOwn(err, "path")) defineDataProp(err, "path", parsed.command);
                if (!hasOwn(err, "spawnargs")) defineDataProp(err, "spawnargs", makeSpawnArgs(parsed.command, parsed.args));
            }
            failSpawnChild(child, err);
            return child;
        }
        if (!handle || handle.errorCode) {
            const code = handle && handle.errorCode ? handle.errorCode : "ENOENT";
            const message = handle && handle.errorMessage ? handle.errorMessage : "spawn failed";
            const err = new makeError(message);
            defineDataProp(err, "code", code);
            defineDataProp(err, "syscall", `spawn ${parsed.command}`);
            defineDataProp(err, "path", parsed.command);
            defineDataProp(err, "spawnargs", makeSpawnArgs(parsed.command, parsed.args));
            failSpawnChild(child, err);
            return child;
        }
        // R3-M2: everything after a successful native spawn is wrapped
        // so a throwing `signal.addEventListener` (or stdio wiring)
        // cannot leak the OS process, the native child slot, or a
        // ref'd read op — the catch kills the child, disposes the
        // abort subscription fault-tolerantly, releases the slot, and
        // rethrows.
        try {
            child.pid = handle.pid;
            setChildId(child, handle.id);
            const state = getChildState(child);
            state.spawned = true;
            // SEC-H4.1: post-exit drain cap mirrors the native maxBuffer
            // (default 10 MiB when the option was unspecified).
            state.drainCapBytes = parsed.nativeOpts.maxBuffer === undefined || parsed.nativeOpts.maxBuffer === null
                ? 10485760
                : parsed.nativeOpts.maxBuffer;
            wireChildStdio(child, parsed.stdio);
            if (signal) {
                state.abortSub = addAbortListener(signal, () => {
                    // SEC-L2/R3-M1: dispose the abort subscription
                    // immediately so a retained child cannot re-fire (or
                    // leak) the listener — and the kill ALWAYS runs even
                    // if disposal throws. R5-H1: kill via the host
                    // directly, never the mutable `child.kill()` (guest
                    // code may have replaced `ChildProcess.prototype.kill`).
                    disposeChildAbortSub(child);
                    const abortId = getChildId(child);
                    if (abortId !== undefined && typeof host.childKill === "function") {
                        try {
                            if (host.childKill(abortId, "SIGKILL") !== false) child.killed = true;
                        } catch {
                            // Fault-tolerant: error emission below still runs.
                        }
                    }
                    if (!state.errorEmitted) {
                        state.errorEmitted = true;
                        const err = makeChildAbortError(signal);
                        scheduleMicrotask(() => child.emit("error", err));
                    }
                });
            }
        } catch (err) {
            try {
                // R5-H1: kill DIRECTLY via the host using the native
                // handle id — NEVER `child.kill("SIGKILL")`, which a
                // hijacked `ChildProcess.prototype.kill` could turn
                // into a no-op and leak the OS process + the 256 slot
                // (the following `releaseChildSlot` would then evict a
                // live child; the Rust `release` guard refuses that
                // for non-killed live children as defence in depth).
                const killId = handle && handle.id !== undefined ? handle.id : getChildId(child);
                if (killId !== undefined && typeof host.childKill === "function") {
                    if (host.childKill(killId, "SIGKILL") !== false) child.killed = true;
                }
            } catch {
                // Fault-tolerant: slot release below must still run.
            }
            disposeChildAbortSub(child);
            releaseChildSlot(child);
            throw err;
        }
        if (parsed.detached) child.unref();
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
        // NCP-24: shell execution stays disabled. A callback caller still
        // receives the ERR_UNSUPPORTED error through its callback (and the
        // synchronous throw is preserved for existing policy tests).
        const err = new makeError("shell execution is disabled in vaeljs");
        defineDataProp(err, "code", "ERR_UNSUPPORTED");
        if (typeof callback === "function") {
            scheduleMicrotask(() => callback(err, "", ""));
        }
        throw err;
    }

    // NCP-21: `fork`/IPC are not implemented; fail loudly with
    // ERR_UNSUPPORTED instead of an undefined-export TypeError.
    function fork() {
        unsupportedChild("fork is not supported in vaeljs (IPC is not available)");
    }

    childProcessMod.exec = exec;
    childProcessMod.spawn = spawn;
    childProcessMod.fork = fork;
    childProcessMod.ChildProcess = ChildProcess;
    Object.freeze(childProcessMod);
