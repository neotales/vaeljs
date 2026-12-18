    // -------------------------------------------------------------------------
    // node:child_process
    // -------------------------------------------------------------------------
    // NCP-01/NCP-23: privilege-drop and identity options are validated with
    // Node error codes and forwarded to the host spawn — never silently
    // dropped. `uid`/`gid` must be numbers (ERR_INVALID_ARG_TYPE) and
    // integers (ERR_OUT_OF_RANGE), matching Node.
    function parseChildIdOption(options, name) {
        const raw = ownOpt(options, name);
        if (raw === undefined) return undefined;
        if (typeof raw !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options.${name}" property must be of type number.${formatArgTypeReceived(raw)}`,
            );
        }
        if (!numberIsInteger(raw) || !numberIsFinite(raw) || raw < 0 || raw > 4294967295) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "options.${name}" is out of range. It must be an integer in the range 0..4294967295. Received ${raw}`,
            );
        }
        // SEC-H2: never silently truncate with `>>> 0` — `4294967296 >>> 0`
        // would wrap to uid 0 (root). Out-of-range values throw above.
        return raw;
    }

    function parseChildArgs(file, argsOrOpts, maybeOpts) {
        const command = assertString(file, "command");
        const args = [];
        let options = objectCreate(null);
        if (argsOrOpts !== undefined && argsOrOpts !== null) {
            if (arrayIsArray(argsOrOpts)) {
                const argCount = argsOrOpts.length;
                if (!numberIsInteger(argCount) || argCount < 0 || argCount > MAX_CHILD_ARGS) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        `args length exceeds maximum (${MAX_CHILD_ARGS})`,
                    );
                }
                for (let i = 0; i < argCount; i++) {
                    // SEC-L2: sparse own-property read so holes never pull
                    // values (or getters) from `Object.prototype`.
                    const a = ownOpt(argsOrOpts, i);
                    if (typeof a !== "string") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `args must be an array of strings.${formatArgTypeReceived(a)}`,
                        );
                    }
                    // R3-L2: defineDataProp so a polluted
                    // Array.prototype setter cannot intercept the write.
                    defineDataProp(args, i, a);
                }
                if (maybeOpts !== undefined && maybeOpts !== null) {
                    if (typeof maybeOpts !== "object") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `options must be an object.${formatArgTypeReceived(maybeOpts)}`,
                        );
                    }
                    options = maybeOpts;
                }
            } else if (typeof argsOrOpts === "object") {
                options = argsOrOpts;
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `args must be an array of strings.${formatArgTypeReceived(argsOrOpts)}`,
                );
            }
        }
        if (ownOpt(options, "shell")) {
            const err = new makeError("shell execution is disabled in vaeljs");
            defineDataProp(err, "code", "ERR_UNSUPPORTED");
            throw err;
        }
        const stdio = parseStdioOption(options);
        let cwd;
        const rawCwd = ownOpt(options, "cwd");
        if (rawCwd !== undefined) {
            cwd = toFsPath(rawCwd);
        }
        let env;
        let clearEnv = false;
        const rawEnv = ownOpt(options, "env");
        if (rawEnv !== undefined) {
            if (rawEnv === null || typeof rawEnv !== "object") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `options.env must be an object.${formatArgTypeReceived(rawEnv)}`,
                );
            }
            const keys = objectKeys(rawEnv);
            if (keys.length > MAX_CHILD_ENV) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    `options.env exceeds maximum entries (${MAX_CHILD_ENV})`,
                );
            }
            env = [];
            let envIdx = 0;
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const val = ownOpt(rawEnv, key);
                if (val !== undefined && val !== null) {
                    defineDataProp(env, envIdx, [stringCoerce(key), stringCoerce(val)]);
                    envIdx++;
                }
            }
            // Explicit `options.env` replaces the environment. Do not overlay overrides.
            clearEnv = true;
        } else {
            env = snapshotProcessEnv();
            clearEnv = true;
        }
        let input;
        const rawInput = ownOpt(options, "input");
        if (rawInput !== undefined && rawInput !== null) {
            input = toBytes(rawInput, "utf8");
        }
        let timeoutMs;
        const rawTimeout = ownOpt(options, "timeout");
        if (rawTimeout !== undefined) {
            if (typeof rawTimeout !== "number" || !numberIsFinite(rawTimeout) || rawTimeout < 0) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "options.timeout must be a non-negative finite number",
                );
            }
            // NCP-15: `timeout: 0` (or truncating to 0) means NO timeout,
            // exactly as Node (`options.timeout > 0` gate); it must not
            // become an already-expired deadline that SIGKILLs the child.
            const truncatedTimeout = mathTrunc(rawTimeout);
            if (truncatedTimeout > 0) timeoutMs = truncatedTimeout;
        }
        let maxBuffer;
        const rawMaxBuffer = ownOpt(options, "maxBuffer");
        if (rawMaxBuffer !== undefined) {
            if (
                typeof rawMaxBuffer !== "number" ||
                !numberIsFinite(rawMaxBuffer) ||
                rawMaxBuffer < 0 ||
                rawMaxBuffer > MAX_MAX_BUFFER
            ) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    `options.maxBuffer must be a non-negative finite number <= ${MAX_MAX_BUFFER}`,
                );
            }
            maxBuffer = mathTrunc(rawMaxBuffer);
        }
        // NCP-01: forward `uid`/`gid`/`groups`/`argv0` instead of dropping
        // them; validate the remaining recognized options loudly instead of
        // ignoring garbage. `signal` is read here but only acted on by
        // async `spawn()` (Node ignores it for the sync/execFile APIs).
        const uid = parseChildIdOption(options, "uid");
        const gid = parseChildIdOption(options, "gid");
        let groups;
        const rawGroups = ownOpt(options, "groups");
        if (rawGroups !== undefined) {
            if (!arrayIsArray(rawGroups)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.groups" property must be of type array.${formatArgTypeReceived(rawGroups)}`,
                );
            }
            // SEC-H2: reject immediately, even for `groups: []`, BEFORE any
            // loop — std cannot apply supplementary groups, so an accepted
            // value would silently inherit the parent's groups, and a fake
            // array-like `{ length: 1e9 }` must never spin a loop.
            unsupportedChild("options.groups is not supported in vaeljs");
        }
        let argv0;
        const rawArgv0 = ownOpt(options, "argv0");
        if (rawArgv0 !== undefined) {
            if (typeof rawArgv0 !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.argv0" property must be of type string.${formatArgTypeReceived(rawArgv0)}`,
                );
            }
            argv0 = rawArgv0;
        }
        const signal = ownOpt(options, "signal");
        let detached = false;
        const rawDetached = ownOpt(options, "detached");
        if (rawDetached !== undefined) {
            if (typeof rawDetached !== "boolean") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.detached" property must be of type boolean.${formatArgTypeReceived(rawDetached)}`,
                );
            }
            detached = rawDetached;
        }
        const rawKillSignal = ownOpt(options, "killSignal");
        if (rawKillSignal !== undefined && typeof rawKillSignal !== "string" && typeof rawKillSignal !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options.killSignal" property must be of type string or number.${formatArgTypeReceived(rawKillSignal)}`,
            );
        }
        for (let boolIdx = 0; boolIdx < 2; boolIdx++) {
            const boolName = boolIdx === 0 ? "windowsHide" : "windowsVerbatimArguments";
            const rawBool = ownOpt(options, boolName);
            if (rawBool !== undefined && typeof rawBool !== "boolean") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.${boolName}" property must be of type boolean.${formatArgTypeReceived(rawBool)}`,
                );
            }
        }
        let encoding = null;
        const rawEncoding = ownOpt(options, "encoding");
        if (rawEncoding !== undefined && rawEncoding !== null && rawEncoding !== "buffer") {
            encoding = normalizeEncoding(rawEncoding);
        }
        const nativeOpts = objectCreate(null);
        nativeOpts.cwd = cwd;
        nativeOpts.env = env;
        nativeOpts.clearEnv = clearEnv;
        nativeOpts.input = input;
        nativeOpts.timeoutMs = timeoutMs;
        nativeOpts.maxBuffer = maxBuffer;
        nativeOpts.uid = uid;
        nativeOpts.gid = gid;
        nativeOpts.groups = groups;
        nativeOpts.argv0 = argv0;
        nativeOpts.stdinMode = stdio[0];
        nativeOpts.stdoutMode = stdio[1];
        nativeOpts.stderrMode = stdio[2];
        return {
            command,
            args,
            nativeOpts,
            encoding,
            stdio,
            signal,
            detached,
        };
    }

    function unsupportedChild(message) {
        const err = new makeError(message);
        defineDataProp(err, "code", "ERR_UNSUPPORTED");
        throw err;
    }

    function parseStdioSlot(value) {
        if (value === null || value === undefined) return "pipe";
        if (typeof value === "number" || typeof value === "object") {
            unsupportedChild("numeric file descriptors and stream objects are not supported for stdio");
        }
        if (typeof value !== "string") {
            unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
        }
        if (value === "pipe" || value === "inherit" || value === "ignore") return value;
        if (value === "ipc" || value === "overlapped") {
            unsupportedChild(`stdio mode '${value}' is not supported`);
        }
        unsupportedChild(`stdio mode '${value}' is not supported`);
    }

    function parseStdioOption(options) {
        const raw = ownOpt(options, "stdio");
        if (raw === undefined) return ["pipe", "pipe", "pipe"];
        if (typeof raw === "string") {
            const mode = parseStdioSlot(raw);
            return [mode, mode, mode];
        }
        if (arrayIsArray(raw)) {
            if (raw.length > 3) {
                unsupportedChild("stdio arrays longer than 3 are not supported");
            }
            const out = ["pipe", "pipe", "pipe"];
            for (let i = 0; i < raw.length && i < 3; i++) {
                // R3-L2: ownOpt so sparse holes never inherit
                // Object.prototype[i]; defineDataProp for the write.
                defineDataProp(out, i, parseStdioSlot(ownOpt(raw, i)));
            }
            return out;
        }
        unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
    }

    function decodeStdio(bytes, encoding) {
        return encoding === null ? toBuffer(bytes) : host.bufferEncode(bytes, encoding);
    }

    function formatChildError(res, stdout, stderr) {
        let message = res.errorMessage;
        if (!message) {
            if (res.truncated) {
                message = "child stdio exceeded maxBuffer";
            } else if (res.timedOut) {
                message = "Command timed out";
            } else if (res.signal) {
                message = `Command failed with signal ${res.signal}`;
            } else {
                message = `Command failed with exit code ${res.status}`;
            }
        }
        const err = new makeError(message);
        // NCP-16: a truncated (`maxBuffer`-overflowing) sync child is an
        // ENOBUFS failure with `status: null`, never a silent status-0
        // success carrying truncated output.
        const code = res.errorCode ?? (res.truncated ? "ENOBUFS" : (res.timedOut ? "ETIMEDOUT" : undefined));
        defineDataProp(err, "code", code);
        defineDataProp(err, "status", res.truncated ? null : res.status);
        defineDataProp(err, "signal", res.signal);
        defineDataProp(err, "stdout", stdout);
        defineDataProp(err, "stderr", stderr);
        defineDataProp(err, "timedOut", res.timedOut);
        return err;
    }

    function validateExecOptions(command, options) {
        if (options !== undefined && options !== null && (typeof options !== "object" || arrayIsArray(options))) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
            );
        }
        return parseChildArgs(command, options);
    }

    const childSyncFields = {
        spawnSync(command, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(command, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            let error;
            if (res.errorCode || res.timedOut || res.truncated) {
                error = formatChildError(res, stdout, stderr);
            }
            // NCP-22: Node's `SpawnSyncReturns` also carries `pid` and
            // `output: [null, stdout, stderr]`.
            return {
                status: res.truncated ? null : res.status,
                signal: res.signal,
                stdout,
                stderr,
                error,
                timedOut: res.timedOut,
                pid: res.pid,
                output: [null, stdout, stderr],
            };
        },
        execFileSync(file, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            if (res.errorCode || res.timedOut || res.truncated || res.status !== 0) {
                throw formatChildError(res, stdout, stderr);
            }
            return stdout;
        },
        execSync(command, options) {
            validateExecOptions(command, options);
            unsupportedChild("shell execution is disabled in vaeljs");
        },
    };

    if (hasAsyncChildProcess) {
        childSyncFields.execFile = function execFile(file, argsOrOptsOrCb, optsOrCb, maybeCb) {
            let argsOrOpts = argsOrOptsOrCb;
            let maybeOpts = optsOrCb;
            let callback = null;
            if (typeof maybeCb === "function") {
                callback = maybeCb;
            } else if (typeof optsOrCb === "function") {
                callback = optsOrCb;
                maybeOpts = undefined;
            } else if (typeof argsOrOptsOrCb === "function") {
                callback = argsOrOptsOrCb;
                argsOrOpts = undefined;
                maybeOpts = undefined;
            }
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const promise = bootPromiseThen(
                host.childExecFileAsync(parsed.command, parsed.args, parsed.nativeOpts),
                (res) => {
                    const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
                    const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
                    if (res.errorCode || res.timedOut || res.truncated || res.status !== 0) {
                        throw formatChildError(res, stdout, stderr);
                    }
                    return { stdout, stderr };
                },
            );
            if (callback !== null) {
                bootPromiseThen(
                    promise,
                    ({ stdout, stderr }) => reflectApplyIntrinsic(callback, undefined, [null, stdout, stderr]),
                    (err) => reflectApplyIntrinsic(callback, undefined, [err, err.stdout ?? "", err.stderr ?? ""]),
                );
                return undefined;
            }
            return promise;
        };
    }

    const childProcessMod = childSyncFields;
